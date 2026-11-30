//! The sessions journal (ARCHITECTURE §7.4 step 2, §7.6 "wintomac crash mid-session").
//!
//! A session is journaled (`Starting`) **before** anything spawns, with everything needed to
//! re-adopt it after a crash of wintomac: the leader pid and pgid and the wineserver pid, each with
//! its start time (so pid reuse cannot fool re-adoption), the prefix and runtime as installed (to
//! rebuild the `PrefixEnv`), and the owning process (pid + start time), so a second wintomac
//! process neither re-adopts a session another live process watches nor misses one whose owner
//! died.
//!
//! - [`SessionJournal`] is the seam. [`FileJournal`] keeps one JSON file per session under
//!   `$DATA/journal/sessions/`, written durably (temp file, `fsync`, rename, directory `fsync`),
//!   which is what `synchronous = FULL` buys in `state.sqlite`. `0040_sessions.sql` declares the
//!   table for the `state.sqlite` journal; a `SqliteJournal` over WP-1.1's connection implements
//!   the same trait at the sync step (`docs/design/interfaces/wtm-supervisor.md`).
//! - The journal may be lost without harm (§5 rule 1): the sweeper cleans up by attribution.
//! - **Stop requests across processes**: `wintomac sessions stop <id>` in another process writes
//!   `<session dir>/stop-request`; the owning process's watcher reads it and runs that rung.
//! - **Host claims** ([`HostClaims`], `$DATA/journal/hosts/<prefix>-<owner pid>.json`): what each
//!   PrefixHost holds in its prefix right now, sessions or not (the Steam client host's
//!   `PrefixProcesses::spawn`, a template build's Wine steps, any tool). `doctor` counts a Wine
//!   process as leaked only while neither a live session nor a live host claim accounts for it
//!   (§18), so `doctor --kill-leaks` never kills another process's client or build.

use serde::{Deserialize, Serialize};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use wtm_model::{
    Digest, GameId, InstalledPrefix, InstalledRuntime, LaunchModel, OutcomeRecord, PrefixId,
    ProcRef, RendererId, SessionId, SessionKind, SessionState, StopMode, UnixPath,
};

/// The process that watches a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Owner {
    pub pid: i32,
    /// Microseconds since the epoch (`ps lstart` precision with `SystemOs`).
    pub start_time: u64,
}

impl Owner {
    /// This process as a journal owner (pid and start time; what the supervisor writes).
    pub fn current() -> Owner {
        use crate::os::Os as _;
        let pid = i32::try_from(std::process::id()).unwrap_or(0);
        let start_time = crate::os::SystemOs
            .process(pid)
            .ok()
            .flatten()
            .map(|p| p.start_time)
            .unwrap_or_else(crate::os::now_micros);
        Owner { pid, start_time }
    }

    /// Whether this owner still runs: its pid lives, is no zombie, and started when the journal
    /// says (pid and start time, as re-adoption decides it; a reused pid is another process).
    pub fn is_alive(&self) -> bool {
        crate::session::owner_alive(&crate::os::SystemOs, self)
    }
}

/// One journaled session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRecord {
    pub schema: u32,
    pub id: SessionId,
    pub state: SessionState,
    pub kind: SessionKind,
    pub game: Option<GameId>,
    /// What `sessions` shows (the game's title, or the exe's stem for `run --exe`).
    pub title: String,
    /// The Windows program (`Program.exe`).
    pub exe: String,
    pub prefix: PrefixId,
    pub renderer: Option<RendererId>,
    pub launch_model: LaunchModel,
    /// `sessions/<game>/<ts>/`.
    pub dir: UnixPath,
    /// `<dir>/wine.log`.
    pub log: UnixPath,
    pub leader: Option<ProcRef>,
    pub pgid: Option<i32>,
    pub wineserver: Option<ProcRef>,
    pub owner: Owner,
    pub plan_inputs_hash: Digest,
    pub started_at_us: u64,
    pub spawned_at_us: Option<u64>,
    pub first_window_at_us: Option<u64>,
    pub ended_at_us: Option<u64>,
    /// The prefix and runtime as installed, to rebuild the `PrefixEnv` at re-adoption.
    pub installed_prefix: InstalledPrefix,
    pub runtime: InstalledRuntime,
    /// Set once the session has ended (also in `<dir>/outcome.json`).
    pub outcome: Option<OutcomeRecord>,
}

impl SessionRecord {
    pub const SCHEMA: u32 = 1;

    pub fn is_live(&self) -> bool {
        !matches!(self.state, SessionState::Exited { .. })
    }

    pub fn outcome_path(&self) -> PathBuf {
        self.dir.as_path().join("outcome.json")
    }

    /// The outcome of a session nobody watched to its end (§7.6: `orphaned`), at `now_us`.
    pub fn orphaned_outcome(&self, now_us: u64) -> wtm_model::OutcomeRecord {
        use wtm_model::{FocusState, GameModeState, Millis};
        OutcomeRecord {
            schema: OutcomeRecord::SCHEMA,
            session: self.id.clone(),
            game: self.game.clone(),
            prefix: self.prefix.clone(),
            renderer: self.renderer.clone(),
            plan_inputs_hash: self.plan_inputs_hash,
            outcome: wtm_model::Outcome::Orphaned,
            focus: FocusState::Cli,
            game_mode: GameModeState::NotEligible,
            elapsed_ms: Millis(now_us.saturating_sub(self.started_at_us) / 1000),
            spawn_ms: self
                .spawned_at_us
                .map(|s| Millis(s.saturating_sub(self.started_at_us) / 1000))
                .unwrap_or(Millis::ZERO),
            leaks: 0,
            attempt: None,
            metrics: Default::default(),
        }
    }
}

/// Where sessions are journaled.
pub trait SessionJournal: Send + Sync {
    /// Inserts or replaces a record, durably.
    fn put(&self, r: &SessionRecord) -> io::Result<()>;
    fn get(&self, id: &SessionId) -> io::Result<Option<SessionRecord>>;
    /// Every record, oldest first.
    fn list(&self) -> io::Result<Vec<SessionRecord>>;
    fn remove(&self, id: &SessionId) -> io::Result<()>;
}

/// One JSON file per session (see the module docs).
#[derive(Debug, Clone)]
pub struct FileJournal {
    dir: PathBuf,
}

/// `$DATA/journal/sessions`.
pub fn journal_dir(data: &Path) -> PathBuf {
    data.join("journal").join("sessions")
}

/// How many ended sessions the journal keeps (the newest); older ones are pruned on insert.
pub const KEEP_ENDED: usize = 200;

impl FileJournal {
    pub fn new(dir: impl Into<PathBuf>) -> FileJournal {
        FileJournal { dir: dir.into() }
    }

    /// The journal of the data root `data`.
    pub fn at_data_root(data: &Path) -> FileJournal {
        FileJournal::new(journal_dir(data))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file(&self, id: &SessionId) -> PathBuf {
        self.dir.join(format!("{}.json", id.as_str()))
    }

    /// The record whose session dir is `dir` (how a caller that made a `SessionIo` finds the
    /// session the supervisor journaled for it).
    pub fn by_dir(&self, dir: &Path) -> io::Result<Option<SessionRecord>> {
        Ok(self
            .list()?
            .into_iter()
            .rev()
            .find(|r| r.dir.as_path() == dir))
    }

    /// Removes the oldest ended records beyond [`KEEP_ENDED`].
    pub fn prune(&self) -> io::Result<usize> {
        let ended: Vec<SessionRecord> = self.list()?.into_iter().filter(|r| !r.is_live()).collect();
        let excess = ended.len().saturating_sub(KEEP_ENDED);
        for r in ended.iter().take(excess) {
            self.remove(&r.id)?;
        }
        Ok(excess)
    }
}

/// Writes `bytes` to `path` durably: a temp sibling, `fsync`, rename, then `fsync` of the dir.
pub fn write_durable(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other(format!("{} has no parent", path.display())))?;
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    std::fs::File::open(dir)?.sync_all()
}

impl SessionJournal for FileJournal {
    fn put(&self, r: &SessionRecord) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(r).map_err(io::Error::other)?;
        write_durable(&self.file(&r.id), &json)
    }

    fn get(&self, id: &SessionId) -> io::Result<Option<SessionRecord>> {
        match std::fs::read(self.file(id)) {
            Ok(b) => serde_json::from_slice(&b)
                .map(Some)
                .map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn list(&self) -> io::Result<Vec<SessionRecord>> {
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut v = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            // A record from a newer schema or a torn file is skipped, never fatal (§5 rule 1).
            if let Ok(b) = std::fs::read(&p)
                && let Ok(r) = serde_json::from_slice::<SessionRecord>(&b)
            {
                v.push(r);
            }
        }
        v.sort_by(|a, b| {
            a.started_at_us
                .cmp(&b.started_at_us)
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
        Ok(v)
    }

    fn remove(&self, id: &SessionId) -> io::Result<()> {
        match std::fs::remove_file(self.file(id)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

// ------------------------------------------------------------------------------------------------
// host claims

/// What one PrefixHost holds in its prefix (see the module docs). The supervisor rewrites it
/// whenever that set changes, writes it before an op's first spawn (so the prefix is claimed
/// before its first process exists), and removes it once the host is idle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostClaim {
    pub schema: u32,
    pub prefix: PrefixId,
    /// The process whose supervisor hosts the prefix.
    pub owner: Owner,
    /// The live processes the host started or adopted (not its wineserver), sorted.
    pub procs: Vec<ProcRef>,
    pub wineserver: Option<ProcRef>,
    /// The process groups of `procs` (each is spawned in its own group), sorted.
    pub pgids: Vec<i32>,
    /// The prefix's `pfx` directory and its wineserver directory
    /// (`/private/tmp/.wine-<uid>/server-<dev>-<ino>`): Wine's helpers run in the prefix (cwd)
    /// in their own groups, and every client of the server maps a file under its directory, so
    /// `doctor` claims what lies under these too (a template being built has no prefix marker
    /// to attribute its processes by).
    pub pfx: PathBuf,
    pub server_dir: Option<PathBuf>,
}

impl HostClaim {
    pub const SCHEMA: u32 = 1;

    /// Whether the claim still holds: its owner runs, or one of its processes does (a process a
    /// host started outlives wintomac's exit, §7.5 "App quit"), each by pid and start time as
    /// re-adoption decides it. The wineserver alone keeps nothing claimed: it exits after its
    /// linger.
    pub fn is_live(&self, alive: &dyn Fn(i32, u64) -> bool) -> bool {
        alive(self.owner.pid, self.owner.start_time)
            || self.procs.iter().any(|p| alive(p.pid, p.start_time))
    }
}

/// `$DATA/journal/hosts`.
pub fn host_claims_dir(data: &Path) -> PathBuf {
    data.join("journal").join("hosts")
}

/// The host claims of one data root: one JSON file per prefix and owning process.
#[derive(Debug, Clone)]
pub struct HostClaims {
    dir: PathBuf,
}

impl HostClaims {
    pub fn new(dir: impl Into<PathBuf>) -> HostClaims {
        HostClaims { dir: dir.into() }
    }

    /// The claims of the data root `data`.
    pub fn at_data_root(data: &Path) -> HostClaims {
        HostClaims::new(host_claims_dir(data))
    }

    /// The claims beside a sessions journal (`…/journal/sessions` → `…/journal/hosts`).
    pub fn beside(sessions: &Path) -> HostClaims {
        HostClaims::new(sessions.parent().unwrap_or(sessions).join("hosts"))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file(&self, prefix: &PrefixId, owner_pid: i32) -> PathBuf {
        self.dir
            .join(format!("{}-{owner_pid}.json", prefix.as_str()))
    }

    /// Writes a claim atomically (temp sibling, rename). Not `fsync`ed: a claim describes running
    /// processes, so one lost in a crash would be stale anyway.
    pub fn put(&self, c: &HostClaim) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.file(&c.prefix, c.owner.pid);
        let tmp = self.dir.join(format!(
            ".{}-{}.tmp-{}",
            c.prefix.as_str(),
            c.owner.pid,
            std::process::id()
        ));
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(c).map_err(io::Error::other)?,
        )?;
        std::fs::rename(&tmp, path)
    }

    pub fn remove(&self, prefix: &PrefixId, owner_pid: i32) -> io::Result<()> {
        match std::fs::remove_file(self.file(prefix, owner_pid)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Every claim on disk, live or not (a torn or newer-schema file is skipped).
    pub fn list(&self) -> io::Result<Vec<HostClaim>> {
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut v = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            if let Ok(b) = std::fs::read(&p)
                && let Ok(c) = serde_json::from_slice::<HostClaim>(&b)
            {
                v.push(c);
            }
        }
        v.sort_by(|a, b| (a.prefix.as_str(), a.owner.pid).cmp(&(b.prefix.as_str(), b.owner.pid)));
        Ok(v)
    }

    /// Removes the claims that no longer hold (their owner and processes are gone).
    pub fn prune(&self, alive: &dyn Fn(i32, u64) -> bool) -> io::Result<usize> {
        let mut n = 0;
        for c in self.list()? {
            if !c.is_live(alive) {
                self.remove(&c.prefix, c.owner.pid)?;
                n += 1;
            }
        }
        Ok(n)
    }
}

/// Reads a session's `outcome.json`.
pub fn read_outcome(path: &Path) -> Option<OutcomeRecord> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// The stop-request file of a session dir.
pub fn stop_request_path(session_dir: &Path) -> PathBuf {
    session_dir.join("stop-request")
}

/// The CLI spelling of a stop rung in a stop request.
pub fn stop_mode_key(m: StopMode) -> &'static str {
    match m {
        StopMode::Graceful => "graceful",
        StopMode::Terminate => "terminate",
        StopMode::Kill => "kill",
    }
}

fn parse_stop_mode(s: &str) -> Option<StopMode> {
    Some(match s.trim() {
        "graceful" => StopMode::Graceful,
        "terminate" => StopMode::Terminate,
        "kill" => StopMode::Kill,
        _ => return None,
    })
}

/// Asks the process that owns a session to run stop rung `mode` (another process's
/// `sessions stop`).
pub fn request_stop(session_dir: &Path, mode: StopMode) -> io::Result<()> {
    write_durable(
        &stop_request_path(session_dir),
        stop_mode_key(mode).as_bytes(),
    )
}

/// Takes a pending stop request, if any.
pub fn take_stop_request(session_dir: &Path) -> Option<StopMode> {
    let p = stop_request_path(session_dir);
    let text = std::fs::read_to_string(&p).ok()?;
    let _ = std::fs::remove_file(&p);
    parse_stop_mode(&text)
}

/// The marker the core's self-healing loop writes into an attempt's session dir before the start
/// (M4 contracts A1, E8): the attempt's 0-based index, which the session's `outcome.json` carries
/// as `attempt`. A session without it is outside the loop (`run --exe`, the canary).
pub const ATTEMPT_FILE: &str = "attempt.txt";

/// Records `index` as the attempt a session dir's session is ([`ATTEMPT_FILE`]).
pub fn write_attempt(session_dir: &Path, index: u8) -> io::Result<()> {
    write_durable(
        &session_dir.join(ATTEMPT_FILE),
        index.to_string().as_bytes(),
    )
}

/// The attempt a session dir's session is, if the loop recorded one.
pub fn read_attempt(session_dir: &Path) -> Option<u8> {
    std::fs::read_to_string(session_dir.join(ATTEMPT_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{FocusState, GameModeState, Millis, Outcome};

    #[test]
    fn the_attempt_marker_round_trips() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read_attempt(d.path()), None);
        write_attempt(d.path(), 2).unwrap();
        assert_eq!(read_attempt(d.path()), Some(2));
        std::fs::write(d.path().join(ATTEMPT_FILE), "x").unwrap();
        assert_eq!(read_attempt(d.path()), None);
    }
    use wtm_testkit::fixtures;

    pub(crate) fn record(dir: &Path, id: &str, started: u64) -> SessionRecord {
        let rt = fixtures::sikarugir(&dir.join("data"));
        let prefix =
            fixtures::scratch_prefix(&dir.join("prefixes"), "j", &rt, wtm_model::SyncMode::Msync)
                .unwrap();
        let sdir = dir.join("sessions").join(id);
        SessionRecord {
            schema: SessionRecord::SCHEMA,
            id: SessionId::new(id).unwrap(),
            state: SessionState::Starting,
            kind: SessionKind::Game,
            game: None,
            title: "hello64".into(),
            exe: "C:\\t\\hello64.exe".into(),
            prefix: prefix.meta.id.clone(),
            renderer: None,
            launch_model: LaunchModel::Plain,
            log: fixtures::path(sdir.join("wine.log")),
            dir: fixtures::path(&sdir),
            leader: Some(ProcRef {
                pid: 42,
                start_time: 7,
            }),
            pgid: Some(42),
            wineserver: None,
            owner: Owner {
                pid: 1,
                start_time: 2,
            },
            plan_inputs_hash: Digest([3; 32]),
            started_at_us: started,
            spawned_at_us: None,
            first_window_at_us: None,
            ended_at_us: None,
            installed_prefix: prefix,
            runtime: rt,
            outcome: None,
        }
    }

    #[test]
    fn records_round_trip_durably_and_list_in_start_order() {
        let d = tempfile::tempdir().unwrap();
        let j = FileJournal::new(d.path().join("journal"));
        assert!(j.list().unwrap().is_empty());
        let a = record(d.path(), "01JC0000000000000000000002", 20);
        let mut b = record(d.path(), "01JC0000000000000000000001", 10);
        j.put(&a).unwrap();
        j.put(&b).unwrap();
        b.state = SessionState::Exited {
            outcome: Outcome::CleanExit { code: 0 },
        };
        b.outcome = Some(OutcomeRecord {
            schema: OutcomeRecord::SCHEMA,
            session: b.id.clone(),
            game: None,
            prefix: b.prefix.clone(),
            renderer: None,
            plan_inputs_hash: Digest([3; 32]),
            outcome: Outcome::CleanExit { code: 0 },
            focus: FocusState::Cli,
            game_mode: GameModeState::NotEligible,
            elapsed_ms: Millis(5),
            spawn_ms: Millis(1),
            leaks: 0,
            attempt: None,
            metrics: Default::default(),
        });
        j.put(&b).unwrap();
        let all = j.list().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], b, "oldest first, the update replaced the record");
        assert_eq!(all[1], a);
        assert!(!all[0].is_live() && all[1].is_live());
        assert_eq!(j.get(&a.id).unwrap().as_ref(), Some(&a));
        assert_eq!(j.by_dir(a.dir.as_path()).unwrap().as_ref(), Some(&a));
        // No temp file is left behind; a torn file is skipped.
        std::fs::write(j.dir().join("torn.json"), b"{").unwrap();
        assert_eq!(j.list().unwrap().len(), 2);
        let names: Vec<String> = std::fs::read_dir(j.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.contains(".tmp-")), "{names:?}");
        j.remove(&a.id).unwrap();
        j.remove(&a.id).unwrap();
        assert!(j.get(&a.id).unwrap().is_none());
    }

    #[test]
    fn stop_requests_are_taken_once() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(take_stop_request(d.path()), None);
        request_stop(d.path(), StopMode::Terminate).unwrap();
        assert_eq!(take_stop_request(d.path()), Some(StopMode::Terminate));
        assert_eq!(take_stop_request(d.path()), None);
    }
}
