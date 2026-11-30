//! Native notifications (ARCHITECTURE §16.1 "Feedback": Dock badge, native notifications).
//!
//! Like the Dock tile ([`crate::dock`]), notifications follow the core's own event bus from Rust:
//! `subscribe` puts a [`NotifyTee`] in front of the UI's channel, so a download that finishes
//! while the window is hidden (and WebKit has suspended the page) is still announced.
//!
//! [`NotifyState`] is pure: it remembers job titles (from `Started` and the snapshot: the job in
//! plain words, never the core's label with its ids and paths, contract-changes "M4.5: polish"
//! item 1) and session titles, and turns the few events worth interrupting the user for into [`Note`]s:
//! - a game install, update or adoption that finished ("Ready to play"), and a few other long jobs
//!   the user waits for (setup, the D3DMetal import, an export, Verify files);
//! - one of those jobs failing, or stopping on a network or disk-space error;
//! - a game that crashed (not an attempt the self-healing loop moved on from: that one gets the
//!   loop's toast, §7.6, and its `FallbackAdvanced` comes before its `Exited`);
//! - Steam needing the user (Valve's login window, or a new QR scan);
//! - a newer wintomac, and error-level notices;
//! - the first note, at the end of onboarding ([`Notifier::ask`]), so that macOS asks for
//!   permission beside /welcome's line on why rather than at a game's "Ready to play".
//!
//! [`Notifier`] decides delivery by [`Policy`]: the product posts a note only while the main
//! window is not focused; a self-test run never posts one (the first notification makes macOS ask
//! for permission, which an unattended run must not trigger) and only records it, for the
//! `ui-slice` suite to read back through `selftest_probe`. The copy comes from `en.json`
//! (`notify` and `notice`), the same catalog the UI uses.

use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use wintomac_core::api::Snapshot;
use wintomac_core::model::{
    CoreError, CoreEvent, EventSink, JobEvent, JobKindTag, NoticeCode, NoticeLevel, Outcome,
    SessionEvent, SessionId, SteamClientState, SteamEvent,
};

/// Notes kept for `selftest_probe` (newest last).
pub const MAX_RECORDS: usize = 32;

/// Longest title or body handed to macOS.
const MAX_TEXT: usize = 240;

/// One notification to post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub body: String,
}

/// What happened to a note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum NoteStatus {
    /// Handed to macOS.
    Delivered,
    /// Not posted: the main window was focused (the user is looking at wintomac).
    Focused,
    /// Not posted: a self-test run (recorded only).
    Suppressed,
    /// macOS refused it.
    Failed,
}

/// A note as `selftest_probe` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NoteRecord {
    pub title: String,
    pub body: String,
    pub status: NoteStatus,
}

/// When notes are posted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// The product: only while the main window is not focused.
    WhenUnfocused,
    /// Self-test runs: never (recorded as [`NoteStatus::Suppressed`]).
    Never,
    /// The attended `notify-live` suite: always (it checks real delivery).
    Always,
}

// --- copy ---------------------------------------------------------------------------------

const EN_JSON: &str = include_str!("../../src/lib/strings/en.json");

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct Text {
    title: String,
    body: String,
}

/// The `notify` section of `en.json`.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotifyCopy {
    installed: Text,
    finished: Text,
    failed: Text,
    interrupted: Text,
    crashed: Text,
    crashed_unknown: Text,
    steam_login: Text,
    steam_reauth: Text,
    update: Text,
    /// The first note, at the end of onboarding ([`Notifier::ask`]).
    welcome: Text,
}

struct Catalog {
    notify: NotifyCopy,
    notice: BTreeMap<String, Text>,
    /// `error`: each error kind's plain copy (`ErrorNotice`'s), by its serde name.
    error: BTreeMap<String, Text>,
    /// `downloads.finishedVerbs`: a running label's first word in its finished form.
    finished_verbs: BTreeMap<String, String>,
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let v: serde_json::Value = serde_json::from_str(EN_JSON).unwrap_or_default();
        Catalog {
            notify: serde_json::from_value(v["notify"].clone()).unwrap_or_default(),
            notice: serde_json::from_value(v["notice"].clone()).unwrap_or_default(),
            error: serde_json::from_value(v["error"].clone()).unwrap_or_default(),
            finished_verbs: serde_json::from_value(v["downloads"]["finishedVerbs"].clone())
                .unwrap_or_default(),
        }
    })
}

/// A job's label once it is done, as `/downloads` shows it (`downloads.ts::finishedLabel`): the
/// core labels jobs as they run ("Installing the game engine"), so a "Done" note would say what
/// is still going on. The first word takes its finished form from the catalog, a trailing
/// ellipsis goes, and a label whose first word is not listed stays as it is.
fn finished_label(label: &str) -> String {
    let text = label.trim_end();
    let text = text
        .strip_suffix('…')
        .or_else(|| text.strip_suffix("..."))
        .unwrap_or(text)
        .trim_end();
    let (first, rest) = text.split_at(text.find(char::is_whitespace).unwrap_or(text.len()));
    match catalog().finished_verbs.get(first) {
        Some(done) => format!("{done}{rest}"),
        None => label.to_owned(),
    }
}

/// Fills `{name}` placeholders (an unknown one is left as is) and clips the result.
fn fill(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for (k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    clip(out.trim())
}

fn clip(s: &str) -> String {
    match s.char_indices().nth(MAX_TEXT) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_owned(),
    }
}

/// A failed or stopped job's `{message}`: the core's own words when the window would show them
/// ([`crate::errorwords::withheld`], the rule of `ErrorNotice`), else the kind's plain copy
/// (`error.<kind>.body`), so no path, id, command or Wine word reaches Notification Center.
fn plain_message(e: &CoreError) -> String {
    if crate::errorwords::withheld(&e.message).is_none() {
        return e.message.clone();
    }
    let kind = serde_json::to_value(e.kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let error = &catalog().error;
    error
        .get(&kind)
        .or_else(|| error.get("internal"))
        .map(|t| t.body.clone())
        .unwrap_or_default()
}

fn note(t: &Text, vars: &[(&str, &str)]) -> Note {
    Note {
        title: fill(&t.title, vars),
        body: fill(&t.body, vars),
    }
}

// --- which events are worth a notification -------------------------------------------------

/// Jobs whose success means "you can play now".
fn installs(k: JobKindTag) -> bool {
    matches!(
        k,
        JobKindTag::SteamInstall
            | JobKindTag::SteamUpdate
            | JobKindTag::SteamAdopt
            | JobKindTag::RunInstaller
    )
}

/// Other long jobs the user waits for.
fn long_jobs(k: JobKindTag) -> bool {
    matches!(
        k,
        JobKindTag::Onboard
            | JobKindTag::ImportGptk
            | JobKindTag::Export
            | JobKindTag::RepairExport
            | JobKindTag::SteamVerify
            | JobKindTag::BuildDiagBundle
    )
}

/// Jobs whose failure is announced (installs, long jobs, and the ones a game waits on).
fn failures(k: JobKindTag) -> bool {
    installs(k)
        || long_jobs(k)
        || matches!(
            k,
            JobKindTag::InstallArtifact
                | JobKindTag::InstallRedists
                | JobKindTag::SteamProvisionClient
                | JobKindTag::SteamRepairClient
        )
}

/// The facts notes are made from. Pure.
#[derive(Debug, Default)]
pub struct NotifyState {
    jobs: BTreeMap<u32, (JobKindTag, String)>,
    titles: BTreeMap<SessionId, String>,
    /// Attempts the loop moved on from (`FallbackAdvanced`), until their `Exited`.
    recovered: BTreeSet<SessionId>,
    client: Option<SteamClientState>,
}

impl NotifyState {
    /// Titles of the snapshot's jobs and of its sessions (after a re-subscribe).
    pub fn snapshot(&mut self, s: &Snapshot) {
        for j in &s.jobs {
            self.jobs.insert(j.id.0, (j.kind, j.title.clone()));
        }
        for v in &s.sessions {
            if !v.title.is_empty() {
                self.titles.insert(v.id.clone(), v.title.clone());
            }
        }
        if let Some(steam) = &s.steam {
            self.client = Some(steam.client_state);
        }
    }

    /// The note `e` calls for, if any.
    pub fn event(&mut self, e: &CoreEvent) -> Option<Note> {
        let c = &catalog().notify;
        match e {
            CoreEvent::Job(j) => self.job(j),
            CoreEvent::Session(SessionEvent::Exited { session, outcome }) => {
                let title = self.titles.remove(session);
                // The loop recovered from it (§7.6): its toast already said what happened.
                if self.recovered.remove(session) {
                    return None;
                }
                match outcome {
                    Outcome::Crash { .. } => Some(match title {
                        Some(t) => note(&c.crashed, &[("title", &t)]),
                        None => note(&c.crashed_unknown, &[]),
                    }),
                    _ => None,
                }
            }
            CoreEvent::Session(SessionEvent::FallbackAdvanced { session, .. }) => {
                self.recovered.insert(session.clone());
                None
            }
            CoreEvent::Steam(SteamEvent::ClientState { state }) => {
                let before = self.client.replace(*state);
                (*state == SteamClientState::NeedsLogin && before != Some(*state))
                    .then(|| note(&c.steam_login, &[]))
            }
            CoreEvent::Steam(SteamEvent::NeedsReauth) => Some(note(&c.steam_reauth, &[])),
            CoreEvent::Notice(n) if n.code == NoticeCode::UpdateAvailable => {
                Some(note(&c.update, &[("message", &n.message)]))
            }
            CoreEvent::Notice(n) if n.level == NoticeLevel::Error => {
                let code = serde_json::to_value(n.code)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default();
                let t = catalog().notice.get(&code)?;
                Some(note(t, &[]))
            }
            _ => None,
        }
    }

    fn job(&mut self, j: &JobEvent) -> Option<Note> {
        let c = &catalog().notify;
        match j {
            JobEvent::Started {
                job,
                job_kind,
                title,
                ..
            } => {
                self.jobs.insert(job.0, (*job_kind, title.clone()));
                None
            }
            JobEvent::Finished { job, .. } => {
                let (kind, label) = self.jobs.remove(&job.0)?;
                let label = finished_label(&label);
                if installs(kind) {
                    Some(note(&c.installed, &[("label", &label)]))
                } else if long_jobs(kind) {
                    Some(note(&c.finished, &[("label", &label)]))
                } else {
                    None
                }
            }
            JobEvent::Failed { job, error, .. } => {
                let (kind, label) = self.jobs.remove(&job.0)?;
                failures(kind).then(|| {
                    note(
                        &c.failed,
                        &[("label", &label), ("message", &plain_message(error))],
                    )
                })
            }
            JobEvent::Cancelled { job } => {
                self.jobs.remove(&job.0);
                None
            }
            // Kept: `job_resume` continues the same job (no new `Started`).
            JobEvent::Interrupted {
                job,
                error: Some(error),
                ..
            } => {
                let (kind, label) = self.jobs.get(&job.0)?.clone();
                failures(kind).then(|| {
                    note(
                        &c.interrupted,
                        &[("label", &label), ("message", &plain_message(error))],
                    )
                })
            }
            _ => None,
        }
    }

    /// Remembers a session's title (`SessionView.title`) so its crash note can name the game.
    pub fn title(&mut self, session: SessionId, title: String) {
        if !title.is_empty() {
            self.titles.insert(session, title);
        }
    }
}

/// Posts a note; `false` when macOS refused it. `lib.rs` points it at the notification plugin.
pub type Poster = Arc<dyn Fn(&Note) -> bool + Send + Sync>;

/// Says whether the main window is focused (then the product does not post).
pub type FocusProbe = Arc<dyn Fn() -> bool + Send + Sync>;

struct Inner {
    state: NotifyState,
    records: VecDeque<NoteRecord>,
}

/// app.log's line for one note: `notification <status>: <title> (body: <n> chars)`. The body's
/// length, not its text (a failure's message may name paths), so app.log alone tells whether a
/// body was handed over (fix/m3-small item 3: the sitting's banner showed a title only).
fn log_line(status: NoteStatus, n: &Note) -> String {
    format!(
        "notification {status:?}: {} (body: {} chars)",
        n.title,
        n.body.chars().count()
    )
}

/// [`NotifyState`] plus the delivery policy and the poster.
pub struct Notifier {
    policy: Policy,
    inner: Mutex<Inner>,
    poster: OnceLock<(Poster, FocusProbe)>,
    /// Set by [`Notifier::mute`]; `observe` then does nothing.
    muted: AtomicBool,
    /// [`Notifier::ask`] ran in this process.
    asked: AtomicBool,
}

impl Notifier {
    pub fn new(policy: Policy) -> Notifier {
        Notifier {
            policy,
            inner: Mutex::new(Inner {
                state: NotifyState::default(),
                records: VecDeque::new(),
            }),
            poster: OnceLock::new(),
            muted: AtomicBool::new(false),
            asked: AtomicBool::new(false),
        }
    }

    /// The policy for a run: self-test runs never post, except the attended `notify-live` suite.
    pub fn policy_for(selftest: Option<&str>) -> Policy {
        match selftest {
            None => Policy::WhenUnfocused,
            Some("notify-live") => Policy::Always,
            Some(_) => Policy::Never,
        }
    }

    pub fn policy(&self) -> Policy {
        self.policy
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Where notes go. Set once, in `setup`; later calls are ignored.
    pub fn set_poster(&self, poster: Poster, focused: FocusProbe) {
        let _ = self.poster.set((poster, focused));
    }

    pub fn snapshot(&self, s: &Snapshot) {
        self.lock().state.snapshot(s);
    }

    /// Remembers a session's title (from `game_play`'s caller, which knows the game).
    pub fn title(&self, session: SessionId, title: String) {
        self.lock().state.title(session, title);
    }

    /// No more notes, for good: the app is quitting. The focus probe waits for the main thread,
    /// which is busy stopping games at that point ([`crate::quit`]), and the event bus runs through
    /// `observe`, so one note would hold up the very session ends the quit is waiting for.
    pub fn mute(&self) {
        self.muted.store(true, Ordering::Relaxed);
    }

    /// One core event: posts its note, if any, under the policy.
    pub fn observe(&self, e: &CoreEvent) {
        if self.muted.load(Ordering::Relaxed) {
            return;
        }
        let Some(n) = self.lock().state.event(e) else {
            return;
        };
        self.deliver(n, false);
    }

    /// The first note, at the end of onboarding (`notifications_ask`, M4.5 G37). macOS asks
    /// whether an app may notify when it posts its first note, and holds that note back while it
    /// asks (`post_note` in `lib.rs`). Posted while the user is on /welcome, whatever the focus,
    /// the question comes beside the page's line on why, and a game's "Ready to play" is not the
    /// note macOS holds back. Once per run; a self-test run only records it (`Suppressed`), and
    /// the quit mutes it. `true` when the note was handed to macOS.
    pub fn ask(&self) -> bool {
        if self.muted.load(Ordering::Relaxed) || self.asked.swap(true, Ordering::Relaxed) {
            return false;
        }
        self.deliver(note(&catalog().notify.welcome, &[]), true) == NoteStatus::Delivered
    }

    /// Posts `n` under the policy (`any_focus`: also while the main window is focused), logs it
    /// and records it for `selftest_probe`.
    fn deliver(&self, n: Note, any_focus: bool) -> NoteStatus {
        let status = match (self.policy, self.poster.get()) {
            (Policy::Never, _) => NoteStatus::Suppressed,
            (_, None) => NoteStatus::Failed,
            (Policy::WhenUnfocused, Some((_, focused))) if !any_focus && focused() => {
                NoteStatus::Focused
            }
            (_, Some((post, _))) => {
                if post(&n) {
                    NoteStatus::Delivered
                } else {
                    NoteStatus::Failed
                }
            }
        };
        log::info!("{}", log_line(status, &n));
        let mut inner = self.lock();
        if inner.records.len() >= MAX_RECORDS {
            inner.records.pop_front();
        }
        inner.records.push_back(NoteRecord {
            title: n.title,
            body: n.body,
            status,
        });
        status
    }

    /// The notes so far, oldest first (`selftest_probe`).
    pub fn records(&self) -> Vec<NoteRecord> {
        self.lock().records.iter().cloned().collect()
    }
}

/// The UI's event sink with the notifier in front of it.
pub struct NotifyTee {
    inner: Arc<dyn EventSink>,
    notifier: Arc<Notifier>,
}

impl NotifyTee {
    pub fn new(inner: Arc<dyn EventSink>, notifier: Arc<Notifier>) -> NotifyTee {
        NotifyTee { inner, notifier }
    }
}

impl EventSink for NotifyTee {
    fn emit(&self, event: CoreEvent) {
        self.notifier.observe(&event);
        self.inner.emit(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use wintomac_core::api::{JobView, SessionView};
    use wintomac_core::model::{
        CoreError, JobId, JobState, Millis, Notice, SessionState, SignatureId,
    };

    /// A started job whose title is `title`; its label is the core's own text, which no note
    /// may carry.
    fn started(id: u32, kind: JobKindTag, title: &str) -> CoreEvent {
        CoreEvent::Job(JobEvent::Started {
            job: JobId(id),
            job_kind: kind,
            label: format!("core label {id} runtime/sikarugir-11.0_1"),
            title: title.into(),
            game: None,
        })
    }

    fn finished(id: u32) -> CoreEvent {
        CoreEvent::Job(JobEvent::Finished {
            job: JobId(id),
            elapsed: Millis(1),
        })
    }

    fn sid(n: u32) -> SessionId {
        SessionId::new(format!("01JC{n:022}")).expect("session id")
    }

    #[test]
    fn notify_copy_is_in_the_catalog() {
        let c = &catalog().notify;
        for t in [
            &c.installed,
            &c.finished,
            &c.failed,
            &c.interrupted,
            &c.crashed,
            &c.crashed_unknown,
            &c.steam_login,
            &c.steam_reauth,
            &c.update,
            &c.welcome,
        ] {
            assert!(
                !t.title.trim().is_empty() && !t.body.trim().is_empty(),
                "{t:?}"
            );
        }
        assert!(c.installed.body.contains("{label}"));
        assert!(c.crashed.title.contains("{title}"));
    }

    #[test]
    fn notify_announces_finished_installs_and_long_jobs_only() {
        let mut s = NotifyState::default();
        assert_eq!(
            s.event(&started(
                1,
                JobKindTag::SteamInstall,
                "Installing Red Eclipse 2"
            )),
            None
        );
        let n = s.event(&finished(1)).expect("an install note");
        assert!(n.body.contains("Installed Red Eclipse 2"), "{n:?}");
        assert_eq!(n.title, catalog().notify.installed.title);
        s.event(&started(2, JobKindTag::SteamRefreshLibrary, "Refreshing"));
        assert_eq!(
            s.event(&finished(2)),
            None,
            "a library refresh is not worth a note"
        );
        s.event(&started(
            3,
            JobKindTag::SteamVerify,
            "Verifying Fallout Shelter",
        ));
        assert_eq!(
            s.event(&finished(3)).map(|n| n.title),
            Some(catalog().notify.finished.title.clone())
        );
        assert_eq!(s.event(&finished(99)), None, "unknown job");
    }

    /// M4.5 polish item 1: a note says the job's title, never the core's label (artifact ids,
    /// prefix ids, Steam app ids, paths under the home folder).
    #[test]
    fn notify_says_the_title_never_the_label() {
        let mut s = NotifyState::default();
        s.event(&CoreEvent::Job(JobEvent::Started {
            job: JobId(5),
            job_kind: JobKindTag::SteamAdopt,
            label: "Adopt the Steam library at /Users/someone/Library/Steam".into(),
            title: "Adopting a Steam library".into(),
            game: None,
        }));
        let n = s.event(&finished(5)).expect("an adoption note");
        assert_eq!(n.title, catalog().notify.installed.title);
        assert!(n.body.contains("Adopted a Steam library"), "{n:?}");
        s.event(&CoreEvent::Job(JobEvent::Started {
            job: JobId(6),
            job_kind: JobKindTag::InstallArtifact,
            label: "Installing component/steamsetup-20240520".into(),
            title: "Installing Valve's Steam installer".into(),
            game: None,
        }));
        let n = s
            .event(&CoreEvent::Job(JobEvent::Failed {
                job: JobId(6),
                error: CoreError::network("Download failed"),
                retryable: true,
            }))
            .expect("a failure note");
        for text in [&n.title, &n.body] {
            assert!(!text.contains("/Users/"), "{n:?}");
            assert!(!text.contains("component/"), "{n:?}");
            assert!(!text.contains("Adopt the"), "{n:?}");
        }
        assert!(
            n.body.contains("Installing Valve's Steam installer"),
            "{n:?}"
        );
    }

    /// Finding 18 (§7.6): the crash of an attempt the loop moved on from gets the loop's toast,
    /// not a note (the core sends its `FallbackAdvanced` first); any other crash still does.
    #[test]
    fn notify_skips_the_crash_of_an_attempt_the_loop_moved_on_from() {
        let mut s = NotifyState::default();
        s.title(sid(1), "d3d11tri".into());
        let crash = Outcome::Crash {
            code: 5,
            signature: SignatureId::new("renderer-dll-init-failed").ok(),
        };
        let exited = |n: u32| {
            CoreEvent::Session(SessionEvent::Exited {
                session: sid(n),
                outcome: crash.clone(),
            })
        };
        let advanced = CoreEvent::Session(SessionEvent::FallbackAdvanced {
            session: sid(1),
            from: wintomac_core::model::RendererId::new("dxmt-0.80").unwrap(),
            to: wintomac_core::model::RendererId::new("dxvk-macos-1.10.3").unwrap(),
            reason: "renderer-dll-init-failed".into(),
            attempt: Some(1),
        });
        assert_eq!(s.event(&advanced), None, "the toast is the UI's");
        assert_eq!(s.event(&exited(1)), None, "a recovered crash posts no note");
        let n = s.event(&exited(2)).expect("another session's crash note");
        assert_eq!(n.title, catalog().notify.crashed_unknown.title);
        // Forgotten at its Exited: a later crash of that id is announced again.
        assert!(s.event(&exited(1)).is_some());
    }

    /// A failed job's note carries the core's message only when the window would show it
    /// (`errorwords.ts`'s rule); a path, id, command or Wine word gives the kind's plain copy.
    #[test]
    fn notify_never_carries_a_message_the_window_withholds() {
        let mut s = NotifyState::default();
        let failed = |s: &mut NotifyState, id: u32, error: CoreError| {
            s.event(&started(
                id,
                JobKindTag::InstallArtifact,
                "Installing the game engine",
            ));
            s.event(&CoreEvent::Job(JobEvent::Failed {
                job: JobId(id),
                error,
                retryable: false,
            }))
            .expect("failed note")
        };
        let copy = |kind: &str| catalog().error.get(kind).map(|t| t.body.clone()).unwrap();
        for (i, (error, kind)) in [
            (
                CoreError::not_found("runtime/sikarugir-11.0_1 is not installed"),
                "notFound",
            ),
            (
                CoreError::conflict("Steam-local-ab12cd34 is still in use, try again later"),
                "conflict",
            ),
            (
                CoreError::internal("wineserver did not stop for /Users/someone/x"),
                "internal",
            ),
            (
                CoreError::conflict("run `jmac steam client provision` first"),
                "conflict",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let raw = error.message.clone();
            let n = failed(&mut s, 10 + i as u32, error);
            assert!(
                !n.body.contains(&raw),
                "{raw:?} reached the note: {}",
                n.body
            );
            assert_eq!(
                n.body,
                format!("Installing the game engine: {}", copy(kind))
            );
        }
        let plain = "DepotDownloader is not installed; install it on the Engines page";
        let n = failed(&mut s, 20, CoreError::not_found(plain));
        assert_eq!(n.body, format!("Installing the game engine: {plain}"));
        // Every error kind has plain copy for this.
        for kind in [
            "notFound",
            "invalidInput",
            "conflict",
            "busy",
            "needsUserAction",
            "network",
            "noSpace",
            "integrity",
            "unsupported",
            "timeout",
            "internal",
        ] {
            assert!(!copy(kind).trim().is_empty(), "{kind}");
        }
    }

    #[test]
    fn notify_announces_failures_interruptions_crashes_and_steam() {
        let mut s = NotifyState::default();
        s.event(&started(5, JobKindTag::SteamInstall, "Installing X"));
        let n = s
            .event(&CoreEvent::Job(JobEvent::Interrupted {
                job: JobId(5),
                error: Some(CoreError::network("The connection dropped")),
                held: false,
            }))
            .expect("interrupted note");
        assert!(n.body.contains("Installing X") && n.body.contains("The connection dropped"));
        // Resumed (no new Started) and then failed: still named.
        let n = s
            .event(&CoreEvent::Job(JobEvent::Failed {
                job: JobId(5),
                error: CoreError::internal("boom"),
                retryable: false,
            }))
            .expect("failed note");
        assert_eq!(n.title, catalog().notify.failed.title);
        s.event(&started(6, JobKindTag::RunCanaries, "Checking graphics"));
        assert_eq!(
            s.event(&CoreEvent::Job(JobEvent::Failed {
                job: JobId(6),
                error: CoreError::internal("x"),
                retryable: false
            })),
            None
        );
        // A crash names the game when the title is known.
        s.title(sid(1), "Fallout Shelter".into());
        let crash = Outcome::Crash {
            code: 5,
            signature: SignatureId::new("unhandled-page-fault").ok(),
        };
        let n = s
            .event(&CoreEvent::Session(SessionEvent::Exited {
                session: sid(1),
                outcome: crash.clone(),
            }))
            .expect("crash note");
        assert!(n.title.contains("Fallout Shelter"), "{n:?}");
        let n = s
            .event(&CoreEvent::Session(SessionEvent::Exited {
                session: sid(2),
                outcome: crash,
            }))
            .expect("crash note");
        assert_eq!(n.title, catalog().notify.crashed_unknown.title);
        assert_eq!(
            s.event(&CoreEvent::Session(SessionEvent::Exited {
                session: sid(3),
                outcome: Outcome::CleanExit { code: 0 }
            })),
            None
        );
        // Valve's login window: once per change into needsLogin.
        let login = CoreEvent::Steam(SteamEvent::ClientState {
            state: SteamClientState::NeedsLogin,
        });
        assert!(s.event(&login).is_some());
        assert_eq!(s.event(&login), None, "no repeat while it stays there");
        assert!(
            s.event(&CoreEvent::Steam(SteamEvent::NeedsReauth))
                .is_some()
        );
        let update = s
            .event(&CoreEvent::Notice(Notice {
                level: NoticeLevel::Info,
                code: NoticeCode::UpdateAvailable,
                message: "jmac 0.2.0 is available".into(),
            }))
            .expect("update note");
        assert!(update.body.contains("0.2.0"));
        assert!(
            s.event(&CoreEvent::Notice(Notice {
                level: NoticeLevel::Error,
                code: NoticeCode::CoreReadOnly,
                message: "x".into(),
            }))
            .is_some()
        );
        assert_eq!(
            s.event(&CoreEvent::Notice(Notice {
                level: NoticeLevel::Info,
                code: NoticeCode::ShaderWarmup,
                message: "x".into(),
            })),
            None
        );
    }

    #[test]
    fn a_done_note_says_what_was_done() {
        assert_eq!(
            finished_label("Installing the game engine"),
            "Installed the game engine"
        );
        assert_eq!(
            finished_label("Install Steam app 588430"),
            "Installed Steam app 588430"
        );
        assert_eq!(finished_label("Rolling back x"), "Rolled back x");
        assert_eq!(finished_label("Installing…"), "Installed");
        assert_eq!(finished_label("Something else"), "Something else");
        assert_eq!(finished_label(""), "");
        let mut s = NotifyState::default();
        s.event(&started(
            1,
            JobKindTag::Onboard,
            "Installing the game engine",
        ));
        let n = s.event(&finished(1)).expect("a note for the setup");
        assert_eq!(n.body, "Installed the game engine");
    }

    #[test]
    fn notify_learns_labels_and_titles_from_the_snapshot() {
        let mut s = NotifyState::default();
        s.snapshot(&Snapshot {
            contract_version: 1,
            jobs: vec![JobView {
                id: JobId(8),
                kind: JobKindTag::SteamInstall,
                label: "Install Steam app 8".into(),
                title: "Installing Y".into(),
                state: JobState::Queued,
                game: None,
                held: false,
            }],
            sessions: vec![SessionView {
                id: sid(4),
                game: None,
                title: "Y".into(),
                state: SessionState::Starting,
                renderer: None,
                prefix: None,
                native_feel: None,
            }],
            steam: None,
            notices: Vec::new(),
        });
        assert!(
            s.event(&finished(8))
                .expect("note")
                .body
                .contains("Installed Y")
        );
        let n = s
            .event(&CoreEvent::Session(SessionEvent::Exited {
                session: sid(4),
                outcome: Outcome::Crash {
                    code: 1,
                    signature: None,
                },
            }))
            .expect("note");
        assert!(n.title.contains('Y'));
    }

    #[test]
    fn notifier_never_posts_in_self_tests_and_skips_a_focused_window() {
        assert_eq!(Notifier::policy_for(None), Policy::WhenUnfocused);
        assert_eq!(Notifier::policy_for(Some("ui-slice")), Policy::Never);
        assert_eq!(Notifier::policy_for(Some("notify-live")), Policy::Always);

        let posted = Arc::new(Mutex::new(Vec::<Note>::new()));
        let focused = Arc::new(AtomicBool::new(false));
        let mk = |policy| {
            let n = Notifier::new(policy);
            let p = posted.clone();
            let f = focused.clone();
            n.set_poster(
                Arc::new(move |note: &Note| {
                    p.lock().unwrap().push(note.clone());
                    true
                }),
                Arc::new(move || f.load(Ordering::Relaxed)),
            );
            n
        };
        let run = |n: &Notifier, id: u32| {
            n.observe(&started(id, JobKindTag::SteamInstall, "Installing Z"));
            n.observe(&finished(id));
        };

        let selftest = mk(Policy::Never);
        run(&selftest, 1);
        assert!(posted.lock().unwrap().is_empty(), "a self-test never posts");
        assert_eq!(selftest.records()[0].status, NoteStatus::Suppressed);

        let product = mk(Policy::WhenUnfocused);
        focused.store(true, Ordering::Relaxed);
        run(&product, 2);
        assert!(posted.lock().unwrap().is_empty(), "focused window");
        focused.store(false, Ordering::Relaxed);
        run(&product, 3);
        assert_eq!(posted.lock().unwrap().len(), 1);
        let statuses: Vec<_> = product.records().iter().map(|r| r.status).collect();
        assert_eq!(statuses, vec![NoteStatus::Focused, NoteStatus::Delivered]);

        let live = mk(Policy::Always);
        focused.store(true, Ordering::Relaxed);
        run(&live, 4);
        assert_eq!(
            posted.lock().unwrap().len(),
            2,
            "notify-live posts even when focused"
        );

        // No poster yet: recorded as failed, nothing panics.
        let early = Notifier::new(Policy::WhenUnfocused);
        run(&early, 5);
        assert_eq!(early.records()[0].status, NoteStatus::Failed);

        // Quitting: the focus probe would wait for the blocked main thread, so it is not asked.
        let quitting = mk(Policy::WhenUnfocused);
        quitting.mute();
        let probes = Arc::new(AtomicBool::new(false));
        let asked = probes.clone();
        let probed = Notifier::new(Policy::WhenUnfocused);
        probed.set_poster(
            Arc::new(|_: &Note| true),
            Arc::new(move || {
                asked.store(true, Ordering::Relaxed);
                false
            }),
        );
        probed.mute();
        run(&quitting, 6);
        run(&probed, 7);
        assert!(!probes.load(Ordering::Relaxed), "the focus probe stays off");
        assert!(quitting.records().is_empty() && probed.records().is_empty());
        assert_eq!(posted.lock().unwrap().len(), 2, "nothing posted");

        // The record ring is bounded.
        let many = Notifier::new(Policy::Never);
        for i in 0..(MAX_RECORDS as u32 + 5) {
            run(&many, 100 + i);
        }
        assert_eq!(many.records().len(), MAX_RECORDS);
    }

    /// M4.5 G37: the end of onboarding posts the first note whatever the focus (macOS asks for
    /// permission then), once per run; a self-test run records it only, and a quit mutes it.
    #[test]
    fn the_first_note_asks_once_whatever_the_focus() {
        let posted = Arc::new(Mutex::new(Vec::<Note>::new()));
        let mk = |policy| {
            let n = Notifier::new(policy);
            let p = posted.clone();
            n.set_poster(
                Arc::new(move |note: &Note| {
                    p.lock().unwrap().push(note.clone());
                    true
                }),
                Arc::new(|| true),
            );
            n
        };
        let product = mk(Policy::WhenUnfocused);
        assert!(product.ask(), "posted while the window is focused");
        assert!(!product.ask(), "once per run");
        let notes = posted.lock().unwrap().clone();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, catalog().notify.welcome.title);
        assert!(!notes[0].body.is_empty());
        assert_eq!(product.records()[0].status, NoteStatus::Delivered);

        let selftest = mk(Policy::Never);
        assert!(!selftest.ask());
        assert_eq!(selftest.records()[0].status, NoteStatus::Suppressed);
        let quitting = mk(Policy::WhenUnfocused);
        quitting.mute();
        assert!(!quitting.ask());
        assert!(quitting.records().is_empty());
        assert_eq!(posted.lock().unwrap().len(), 1, "nothing else posted");
    }

    /// Every kind of note reaches the poster with its body, unchanged and not empty, and the
    /// record `selftest_probe` reads is what was posted (fix/m3-small item 3: the M3 sitting's
    /// banner showed "Ready to play" without "Installing Spooky's Jump Scare Mansion"; the body
    /// left wintomac, and macOS's own log shows it arrived). A regression guard: this held before
    /// fix/m3-small too. What the item changed, the app.log line, is
    /// `the_log_line_counts_the_body_without_its_text`'s.
    #[test]
    fn every_note_reaches_the_poster_with_its_body() {
        let posted = Arc::new(Mutex::new(Vec::<Note>::new()));
        let n = Notifier::new(Policy::Always);
        let p = posted.clone();
        n.set_poster(
            Arc::new(move |note: &Note| {
                p.lock().unwrap().push(note.clone());
                true
            }),
            Arc::new(|| false),
        );
        let failed = |id: u32| {
            CoreEvent::Job(JobEvent::Failed {
                job: JobId(id),
                error: CoreError::network("offline"),
                retryable: false,
            })
        };
        n.observe(&started(
            1,
            JobKindTag::SteamInstall,
            "Installing Spooky's Jump Scare Mansion",
        ));
        n.observe(&finished(1));
        n.observe(&started(
            2,
            JobKindTag::Onboard,
            "Installing the game engine",
        ));
        n.observe(&finished(2));
        n.observe(&started(
            3,
            JobKindTag::SteamVerify,
            "Verifying Fallout Shelter",
        ));
        n.observe(&failed(3));
        n.title(sid(9), "Red Eclipse 2".into());
        n.observe(&CoreEvent::Session(SessionEvent::Exited {
            session: sid(9),
            outcome: Outcome::Crash {
                code: 3,
                signature: None,
            },
        }));
        n.observe(&CoreEvent::Session(SessionEvent::Exited {
            session: sid(10),
            outcome: Outcome::Crash {
                code: 3,
                signature: None,
            },
        }));
        n.observe(&CoreEvent::Steam(SteamEvent::ClientState {
            state: SteamClientState::NeedsLogin,
        }));
        n.observe(&CoreEvent::Steam(SteamEvent::NeedsReauth));
        n.observe(&CoreEvent::Notice(Notice {
            level: NoticeLevel::Info,
            code: NoticeCode::UpdateAvailable,
            message: "jmac 0.2.0 is available".into(),
        }));
        n.observe(&CoreEvent::Notice(Notice {
            level: NoticeLevel::Error,
            code: NoticeCode::CoreReadOnly,
            message: "x".into(),
        }));
        let posted = posted.lock().unwrap().clone();
        let records = n.records();
        assert_eq!(posted.len(), 9, "{posted:?}");
        assert_eq!(records.len(), posted.len());
        for (note, rec) in posted.iter().zip(&records) {
            assert!(!note.title.is_empty() && !note.body.is_empty(), "{note:?}");
            assert_eq!((&rec.title, &rec.body), (&note.title, &note.body));
            assert_eq!(rec.status, NoteStatus::Delivered);
        }
        assert_eq!(posted[0].title, catalog().notify.installed.title);
        assert_eq!(posted[0].body, "Installed Spooky's Jump Scare Mansion");
        assert!(posted[2].body.contains("offline"), "{:?}", posted[2]);
        assert!(posted[3].title.contains("Red Eclipse 2"), "{:?}", posted[3]);
    }

    /// app.log's line for a note (fix/m3-small item 3): its status, its title and the body's
    /// length in characters, never the body's text. The sitting's next run of `notify-live` reads
    /// it to tell whether a body was handed to macOS.
    #[test]
    fn the_log_line_counts_the_body_without_its_text() {
        let n = Note {
            title: "Ready to play".into(),
            body: "Installing Spooky's Jump Scare Mansion".into(),
        };
        let line = log_line(NoteStatus::Delivered, &n);
        assert_eq!(
            line,
            "notification Delivered: Ready to play (body: 38 chars)"
        );
        assert!(!line.contains("Spooky"), "{line}");
        // Characters, not bytes (15 bytes here).
        let n = Note {
            title: "Crashed".into(),
            body: "Café — 1 €".into(),
        };
        assert_eq!(
            log_line(NoteStatus::Failed, &n),
            "notification Failed: Crashed (body: 10 chars)"
        );
        let n = Note {
            title: "x".into(),
            body: String::new(),
        };
        assert_eq!(
            log_line(NoteStatus::Suppressed, &n),
            "notification Suppressed: x (body: 0 chars)"
        );
    }

    #[test]
    fn notify_tee_forwards_every_event() {
        struct Count(Mutex<usize>);
        impl EventSink for Count {
            fn emit(&self, _e: CoreEvent) {
                *self.0.lock().unwrap() += 1;
            }
        }
        let inner = Arc::new(Count(Mutex::new(0)));
        let notifier = Arc::new(Notifier::new(Policy::Never));
        let tee = NotifyTee::new(inner.clone(), notifier.clone());
        tee.emit(started(1, JobKindTag::SteamInstall, "Installing W"));
        tee.emit(finished(1));
        assert_eq!(*inner.0.lock().unwrap(), 2);
        assert_eq!(notifier.records().len(), 1);
        assert_eq!(fill("{a} and {b}", &[("a", "x")]), "x and {b}");
        assert_eq!(
            clip(&"é".repeat(MAX_TEXT + 3)).chars().count(),
            MAX_TEXT + 1
        );
    }
}
