//! Whether a wineserver lived across a change of the macOS main display (ARCHITECTURE §7.2
//! "Displays"; fix/m45-display-change).
//!
//! Wine's display state in a live wineserver does not follow a change of the macOS **main**
//! display: new processes then see a 1024x768 screen with a placeholder monitor and the removed
//! display's (or no) mode list, and nothing lighter than a new server repairs it (measured,
//! 2026-11-29: `ChangeDisplaySettingsEx`, a `WM_DISPLAYCHANGE` broadcast, a new `explorer`, the
//! volatile `Control\Video` key removed). A display that is not main coming or going, and a mode
//! change, are followed correctly, and the server is right again once the display it started
//! under is main again.
//!
//! So each wineserver the supervisor starts gets a [`DisplayTopology`] read **before** it is
//! spawned (the change may come seconds into the start-up), kept on its `Server` and in a small
//! file per prefix ([`ServerDisplayRecord`], keyed by the server's pid and start time) for the
//! processes that come later: a CLI run, an app that adopts a server. The supervisor only records
//! and reports ([`crate::Supervisor::server_displays`]); it never ends a server for it. The
//! core's sessions service decides (`sessions::displays`).
//!
//! [`displays_stale`] is the one rule. It gets the history too (every distinct topology read
//! while the server lived, from the monitor's poll and from each query), so it can be tightened
//! or loosened from evidence without touching anything else.

use crate::os::{Os, same_start};
use crate::procs::{ExeClass, Reason};
use crate::supervisor::{Host, Inner, Supervisor};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use wtm_model::{DisplaysSinceStart, PrefixId, ProcRef, ServerDisplayState, ServerDisplays};

/// One online display: its CoreGraphics id and the id of the display it mirrors (0: none). Ids
/// only, never a name or a serial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayRef {
    pub id: u32,
    pub mirrors: u32,
}

/// The online displays, the main one first and the rest by id. No mode, no size, no refresh
/// rate, no sleep state: a game that switches the display's mode changes nothing here.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayTopology {
    pub displays: Vec<DisplayRef>,
}

impl DisplayTopology {
    /// From `(id, mirrors)` pairs with the main display first
    /// (`wtm_sys::display::online_topology`); `None` for no display at all, which is "cannot
    /// tell", never a state to compare.
    pub fn from_main_first(pairs: &[(u32, u32)]) -> Option<DisplayTopology> {
        let (main, rest) = pairs.split_first()?;
        let of = |&(id, mirrors): &(u32, u32)| DisplayRef { id, mirrors };
        let mut displays = vec![of(main)];
        let mut rest: Vec<DisplayRef> = rest.iter().map(of).collect();
        rest.sort_by_key(|d| d.id);
        displays.extend(rest);
        Some(DisplayTopology { displays })
    }

    /// The main display's id.
    pub fn main(&self) -> Option<u32> {
        self.displays.first().map(|d| d.id)
    }

    /// The ids, main first (what the log lines show).
    pub fn ids(&self) -> Vec<u32> {
        self.displays.iter().map(|d| d.id).collect()
    }
}

/// **The rule**: whether a wineserver that started under `at_start` is wrong under `now`.
///
/// Today: the main display is another one than at its start. From the reproduction of
/// 2026-11-29 (a virtual display, Sikarugir 11.0_1, macOS 27.2.1): removing the main display and
/// attaching a display that becomes main both break a live server; a display that is not main
/// coming or going, and a mode-only change, are followed; and going back to the first main
/// display makes the server right again, so nothing here is sticky. `seen` (the other topologies
/// read while the server lived, oldest first) is not consulted for that reason; it is here so
/// that a stricter rule ("ever saw another main display") is a change to this function alone.
///
/// What the reproduction measured exactly is "right only while the main display is the one the
/// server's display state was **filled** with" (at its first GUI query), and nothing outside
/// Wine tells when that was. The start is the reference it named as the safe one, and the rule
/// departs from the measured one in three known places, all left as they are until the attended
/// check (ATTENDED_QUEUE row 76) says otherwise:
///
/// - **Stale, though harmless:** a server nobody asked about displays yet (a warm host alone)
///   whose main display changed. It costs a game prefix about a second.
/// - **Stale, though harmless in the one case tried:** the first main display comes back under
///   another id. Every virtual display got a new id and Wine was right again (E4 a2); a real
///   monitor that returns under a new id is untested, so it counts as another display.
/// - **Not stale, though probably wrong** (not tried): the main display changed before the
///   state was filled, the state was filled under the other display, and the first one is main
///   again. It needs a change inside the server's first seconds and its undoing before the next
///   Play (a dock that drops and returns while Steam starts), or a launch the step had to leave
///   on the old server. `seen` holds what such a rule would need.
pub fn displays_stale(
    at_start: &DisplayTopology,
    seen: &[DisplayTopology],
    now: &DisplayTopology,
) -> bool {
    let _ = seen;
    at_start.main() != now.main()
}

/// [`displays_stale`] with what is not known: without a reading at the start or now (no
/// window-server session, a server nobody recorded) the answer is `Unknown`, which every decision
/// treats as "leave it".
pub fn since_start(
    at_start: Option<&DisplayTopology>,
    seen: &[DisplayTopology],
    now: Option<&DisplayTopology>,
) -> DisplaysSinceStart {
    match (at_start, now) {
        (Some(a), Some(n)) if displays_stale(a, seen, n) => DisplaysSinceStart::Changed,
        (Some(_), Some(_)) => DisplaysSinceStart::Same,
        _ => DisplaysSinceStart::Unknown,
    }
}

/// How many other topologies a server's history keeps.
pub const SEEN_MAX: usize = 8;

/// Adds `now` to a server's history if it is neither the start's nor in it already; whether it
/// was added. A full history keeps its oldest entries.
pub fn note_seen(
    at_start: Option<&DisplayTopology>,
    seen: &mut Vec<DisplayTopology>,
    now: &DisplayTopology,
) -> bool {
    if at_start == Some(now) || seen.contains(now) || seen.len() >= SEEN_MAX {
        return false;
    }
    seen.push(now.clone());
    true
}

/// Where the supervisor reads the display topology. A seam of its own, not part of [`Os`]: a
/// test or a harness replaces this one read and nothing else.
pub trait DisplaySource: Send + Sync {
    /// The topology now; `None` when it cannot be told. Blocking (a window-server call).
    fn topology(&self) -> Option<DisplayTopology>;

    /// How often the monitor reads it while a server is tracked.
    fn poll(&self) -> Duration {
        Duration::from_secs(1)
    }
}

/// The Mac's displays (`wtm_sys::display::online_topology`).
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemDisplays;

impl DisplaySource for SystemDisplays {
    fn topology(&self) -> Option<DisplayTopology> {
        DisplayTopology::from_main_first(&wtm_sys::display::online_topology()?)
    }
}

/// A topology a test sets ([`DisplaySource`] for T1, the core's fake-Wine cases and the one
/// real-Wine case, which cannot unplug a monitor).
#[derive(Debug)]
pub struct SetDisplays {
    now: Mutex<Option<DisplayTopology>>,
    poll: Duration,
}

impl SetDisplays {
    /// `main_first`: display ids, the main one first (none mirrors); empty for "cannot tell".
    pub fn new(main_first: &[u32]) -> SetDisplays {
        SetDisplays {
            now: Mutex::new(Self::of(main_first)),
            poll: Duration::from_millis(50),
        }
    }

    /// One display that never changes: what a test world's supervisor reads when its case is
    /// not about displays, so that the Mac's own (a monitor plugged in during a suite run, a
    /// virtual display another test adds) are no part of it.
    pub fn fixed() -> std::sync::Arc<SetDisplays> {
        std::sync::Arc::new(SetDisplays::new(&[1]))
    }

    fn of(main_first: &[u32]) -> Option<DisplayTopology> {
        let pairs: Vec<(u32, u32)> = main_first.iter().map(|id| (*id, 0)).collect();
        DisplayTopology::from_main_first(&pairs)
    }

    pub fn set(&self, main_first: &[u32]) {
        *self.now.lock().unwrap_or_else(|p| p.into_inner()) = Self::of(main_first);
    }
}

impl DisplaySource for SetDisplays {
    fn topology(&self) -> Option<DisplayTopology> {
        self.now.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn poll(&self) -> Duration {
        self.poll
    }
}

/// What is known about the displays of one prefix's wineserver, on disk for the processes that
/// did not start it (`$DATA/journal/servers/<prefix>.json`). It may be lost without harm: a
/// server without a record counts from the moment it is first seen ([`ServerDisplayRecord::adopted`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerDisplayRecord {
    pub schema: u32,
    pub prefix: PrefixId,
    /// The server this is about; a record of another server (pid or start time) is no record.
    pub server: ProcRef,
    /// The topology read before the server was spawned; `None` when it could not be read.
    pub at_start: Option<DisplayTopology>,
    /// The other topologies read while it lived, oldest first, at most [`SEEN_MAX`].
    pub seen: Vec<DisplayTopology>,
    /// `at_start` is the topology at the first sighting of a server nobody recorded (one a jmac
    /// before this record existed started, or one Wine started by itself), not at its start.
    pub adopted: bool,
}

impl ServerDisplayRecord {
    pub const SCHEMA: u32 = 1;

    /// What is known of a server nobody could read: nothing (`Unknown` to every question).
    pub(crate) fn unknown(prefix: &PrefixId) -> ServerDisplayRecord {
        ServerDisplayRecord {
            schema: Self::SCHEMA,
            prefix: prefix.clone(),
            server: ProcRef {
                pid: 0,
                start_time: 0,
            },
            at_start: None,
            seen: Vec::new(),
            adopted: true,
        }
    }
}

/// The directory of [`ServerDisplayRecord`]s.
#[derive(Debug, Clone)]
pub struct ServerDisplayRecords {
    dir: PathBuf,
}

impl ServerDisplayRecords {
    pub fn new(dir: impl Into<PathBuf>) -> ServerDisplayRecords {
        ServerDisplayRecords { dir: dir.into() }
    }

    /// The records of the data root `data` (`<data>/journal/servers`).
    pub fn at_data_root(data: &Path) -> ServerDisplayRecords {
        ServerDisplayRecords::beside(&crate::journal::journal_dir(data))
    }

    /// The records beside a sessions journal (`…/journal/sessions` → `…/journal/servers`).
    pub fn beside(sessions: &Path) -> ServerDisplayRecords {
        ServerDisplayRecords::new(sessions.parent().unwrap_or(sessions).join("servers"))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file(&self, prefix: &PrefixId) -> PathBuf {
        self.dir.join(format!("{}.json", prefix.as_str()))
    }

    /// Writes a record atomically (temp sibling, rename). Not `fsync`ed: it describes a running
    /// process.
    pub fn put(&self, r: &ServerDisplayRecord) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self
            .dir
            .join(format!(".{}.tmp-{}", r.prefix.as_str(), std::process::id()));
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(r).map_err(io::Error::other)?,
        )?;
        std::fs::rename(&tmp, self.file(&r.prefix))
    }

    /// The prefix's record, whatever server it names (a torn or newer-schema file is none).
    pub fn read(&self, prefix: &PrefixId) -> Option<ServerDisplayRecord> {
        let r: ServerDisplayRecord =
            serde_json::from_slice(&std::fs::read(self.file(prefix)).ok()?).ok()?;
        (r.schema == ServerDisplayRecord::SCHEMA && &r.prefix == prefix).then_some(r)
    }

    /// The record of exactly `server` in `prefix`.
    pub fn get(&self, prefix: &PrefixId, server: ProcRef) -> Option<ServerDisplayRecord> {
        self.read(prefix).filter(|r| {
            r.server.pid == server.pid && same_start(r.server.start_time, server.start_time)
        })
    }

    pub fn remove(&self, prefix: &PrefixId) -> io::Result<()> {
        match std::fs::remove_file(self.file(prefix)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Removes the records whose server is gone; how many.
    pub fn prune(&self, alive: &dyn Fn(ProcRef) -> bool) -> io::Result<usize> {
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let mut n = 0;
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let gone = std::fs::read(&p)
                .ok()
                .and_then(|b| serde_json::from_slice::<ServerDisplayRecord>(&b).ok())
                .is_none_or(|r| !alive(r.server));
            if gone {
                std::fs::remove_file(&p)?;
                n += 1;
            }
        }
        Ok(n)
    }
}

/// Whether `server` still runs (pid and start time, not a zombie).
pub(crate) fn server_alive(os: &dyn Os, server: ProcRef) -> bool {
    matches!(
        os.process(server.pid),
        Ok(Some(p)) if !p.zombie && same_start(p.start_time, server.start_time)
    )
}

impl Inner {
    /// Writes a server's record; a failure is only logged (the server then counts from its first
    /// sighting for other processes).
    pub(crate) fn put_display_record(&self, r: &ServerDisplayRecord) {
        if let Err(e) = self.server_displays.put(r) {
            tracing::warn!(prefix = %r.prefix, error = %e, "a wineserver's display record could not be written");
        }
    }

    /// The record of a server this supervisor did not start: the one its starter left, else a
    /// new one that counts from `now` (the first sighting), written and said once. Blocking.
    ///
    /// A server without a record is one a jmac before this record existed started, one Wine
    /// started by itself (a client relaunching itself after its server went), or one whose
    /// record could not be written. It is vouched for from now, never taken for stale: that can
    /// miss a change in its own first seconds, and can never end a server that is fine.
    pub(crate) fn display_record(
        &self,
        prefix: &PrefixId,
        server: ProcRef,
        now: Option<DisplayTopology>,
    ) -> ServerDisplayRecord {
        if let Some(r) = self.server_displays.get(prefix, server) {
            return r;
        }
        tracing::info!(
            prefix = %prefix,
            pid = server.pid,
            displays = ?now.as_ref().map(DisplayTopology::ids),
            "a wineserver without a display record: its displays count from now"
        );
        let r = ServerDisplayRecord {
            schema: ServerDisplayRecord::SCHEMA,
            prefix: prefix.clone(),
            server,
            at_start: now,
            seen: Vec::new(),
            adopted: true,
        };
        self.put_display_record(&r);
        r
    }

    /// Adds `now` to the history of every tracked server that has not seen it, on disk too, and
    /// says so once per server and topology. Blocking (the monitor's poll and each query).
    pub(crate) fn note_displays(&self, now: &DisplayTopology) {
        let hosts: Vec<std::sync::Arc<Host>> = self
            .hosts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect();
        for h in hosts {
            let noted = {
                let mut st = h.state();
                let Some(sv) = st.server.as_mut() else {
                    continue;
                };
                if !note_seen(sv.at_start.as_ref(), &mut sv.seen, now) {
                    continue;
                }
                let server = ProcRef {
                    pid: sv.pid,
                    start_time: sv.start_time,
                };
                (server, sv.at_start.clone(), sv.seen.clone())
            };
            let (server, at_start, seen) = noted;
            let mut r = self
                .server_displays
                .get(&h.id, server)
                .unwrap_or(ServerDisplayRecord {
                    schema: ServerDisplayRecord::SCHEMA,
                    prefix: h.id.clone(),
                    server,
                    at_start: at_start.clone(),
                    seen: Vec::new(),
                    adopted: false,
                });
            // What another process's poll recorded stays.
            for t in &seen {
                note_seen(r.at_start.as_ref(), &mut r.seen, t);
            }
            tracing::info!(
                prefix = %h.id,
                pid = server.pid,
                at_start = ?at_start.as_ref().map(DisplayTopology::ids),
                now = ?now.ids(),
                since_start = ?since_start(at_start.as_ref(), &seen, Some(now)),
                "the displays changed under a live wineserver"
            );
            self.put_display_record(&r);
        }
    }

    /// The tracked live server of `host` with its baseline and history.
    fn tracked_displays(
        &self,
        host: &Host,
    ) -> Option<(ProcRef, Option<DisplayTopology>, Vec<DisplayTopology>)> {
        let server = self.live_server(host)?;
        let st = host.state();
        let sv = st.server.as_ref()?;
        Some((server, sv.at_start.clone(), sv.seen.clone()))
    }

    /// Whether a program runs in the prefix, and whether a Steam client process does: the
    /// processes attributed to it by class (the classes a session's end goes by, §7.4 step 9).
    /// A program is one that is neither the server, one of Wine's system processes nor the
    /// Steam client's. A process table that cannot be read counts as both.
    fn programs_in(&self, host: &Host) -> (bool, bool) {
        let Ok(snap) = Inner::snapshot(&*self.os) else {
            return (true, true);
        };
        let me = i32::try_from(std::process::id()).unwrap_or(0);
        let all = snap.attribute(&host.scope(), me);
        let of = |class: ExeClass| {
            all.iter().filter(move |a| {
                a.class == class
                    && a.reason != Reason::RuntimeOnly
                    && !crate::procs::is_wineserver(&a.args)
            })
        };
        // Which programs, for the log of a server that is left because of them: the Windows
        // file names only (an argv holds paths under the user's home).
        let programs: Vec<&str> = of(ExeClass::Game)
            .filter_map(|a| crate::procs::windows_exe(&a.args))
            .map(crate::procs::file_name)
            .take(5)
            .collect();
        let in_use = of(ExeClass::Game).next().is_some();
        if in_use {
            tracing::info!(prefix = %host.id, ?programs, "programs run in a prefix whose wineserver saw the main display change");
        }
        (in_use, of(ExeClass::Steam).next().is_some())
    }
}

impl Supervisor {
    /// The live wineserver of `prefix` and whether the displays changed under it
    /// ([`displays_stale`]), measured from the topology read before it was spawned, or at its
    /// first sighting for a server nobody recorded. Blocking; starts and stops nothing. What
    /// `PrefixProcesses::server_displays` answers.
    ///
    /// For a prefix this supervisor has not attached it answers from the record alone:
    /// `NoServer` without a record of a live server (nothing to compare, and every cold launch
    /// of a CLI process asks), the server's state when it is not `Changed`, and `NotAttached`
    /// when it is, so the caller attaches the prefix and asks again (whether a program runs
    /// there takes the prefix).
    pub fn server_displays(&self, prefix: &PrefixId) -> ServerDisplayState {
        let inner = &self.inner;
        let Some(host) = inner.host_opt(prefix) else {
            let Some(r) = inner
                .server_displays
                .read(prefix)
                .filter(|r| server_alive(&*inner.os, r.server))
            else {
                return ServerDisplayState::NoServer;
            };
            let now = inner.displays.topology();
            return match since_start(r.at_start.as_ref(), &r.seen, now.as_ref()) {
                DisplaysSinceStart::Changed => ServerDisplayState::NotAttached,
                since_start => ServerDisplayState::Serving(ServerDisplays {
                    server: r.server,
                    since_start,
                    in_use: false,
                    steam_client: false,
                }),
            };
        };
        let now = inner.displays.topology();
        if let Some(now) = &now {
            inner.note_displays(now);
        }
        let (server, at_start, seen) = match inner.tracked_displays(&host) {
            Some(t) => t,
            None => {
                // Another process's server (a CLI's warm, the app's Steam client).
                let Some(pid) = inner.existing_server(&host) else {
                    return ServerDisplayState::NoServer;
                };
                let Some(info) = inner.os.process(pid).ok().flatten().filter(|p| !p.zombie) else {
                    return ServerDisplayState::NoServer;
                };
                let server = ProcRef {
                    pid,
                    start_time: info.start_time,
                };
                let mut r = inner.display_record(prefix, server, now.clone());
                if let Some(now) = &now
                    && note_seen(r.at_start.as_ref(), &mut r.seen, now)
                {
                    inner.put_display_record(&r);
                }
                (server, r.at_start, r.seen)
            }
        };
        let since_start = since_start(at_start.as_ref(), &seen, now.as_ref());
        let (in_use, steam_client) = if since_start == DisplaysSinceStart::Changed {
            inner.programs_in(&host)
        } else {
            (false, false)
        };
        ServerDisplayState::Serving(ServerDisplays {
            server,
            since_start,
            in_use,
            steam_client,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(main_first: &[u32]) -> DisplayTopology {
        let pairs: Vec<(u32, u32)> = main_first.iter().map(|id| (*id, 0)).collect();
        DisplayTopology::from_main_first(&pairs).unwrap()
    }

    #[test]
    fn display_topology_keeps_main_first_and_sorts_the_rest() {
        let d = DisplayTopology::from_main_first(&[(5, 0), (9, 0), (1, 5), (3, 0)]).unwrap();
        assert_eq!(d.ids(), vec![5, 1, 3, 9]);
        assert_eq!(d.main(), Some(5));
        assert_eq!(d.displays[1], DisplayRef { id: 1, mirrors: 5 });
        // The same displays listed in another order are the same topology.
        assert_eq!(
            d,
            DisplayTopology::from_main_first(&[(5, 0), (3, 0), (9, 0), (1, 5)]).unwrap()
        );
        // No display is "cannot tell", never a topology.
        assert_eq!(DisplayTopology::from_main_first(&[]), None);
    }

    /// The reproduction's table (see [`displays_stale`]): only another main display counts.
    #[test]
    fn displays_stale_when_the_main_display_is_another_one() {
        let builtin = 1;
        let external = 5;
        // The reported case: the external was main, it was unplugged (E1).
        assert!(displays_stale(
            &t(&[external, builtin]),
            &[],
            &t(&[builtin])
        ));
        // A display that becomes main is attached to a live server (E5).
        assert!(displays_stale(
            &t(&[builtin]),
            &[],
            &t(&[external, builtin])
        ));
        // The same set with the other display main.
        assert!(displays_stale(
            &t(&[external, builtin]),
            &[],
            &t(&[builtin, external])
        ));
        // A replugged display that comes back under another id is another display. (With a
        // virtual display Wine was right again there, E4 a2; a real monitor is untested, so
        // the rule stays on the careful side: see `displays_stale`.)
        assert!(displays_stale(
            &t(&[external, builtin]),
            &[],
            &t(&[23, builtin])
        ));
    }

    #[test]
    fn displays_not_stale_while_the_main_display_stays() {
        let (builtin, external) = (1, 5);
        // Nothing changed.
        assert!(!displays_stale(&t(&[builtin]), &[], &t(&[builtin])));
        // A display that is not main was removed (E3) or attached (E5b).
        assert!(!displays_stale(
            &t(&[builtin, external]),
            &[],
            &t(&[builtin])
        ));
        assert!(!displays_stale(
            &t(&[builtin]),
            &[],
            &t(&[builtin, external])
        ));
        // Mirroring began: the main display is the same one.
        let mirrored = DisplayTopology::from_main_first(&[(builtin, 0), (external, builtin)]);
        assert!(!displays_stale(
            &t(&[builtin, external]),
            &[],
            &mirrored.unwrap()
        ));
        // Away and back (E4 a2, E5 after the removal): the server is right again, whatever was
        // seen in between.
        let seen = [t(&[builtin])];
        assert!(!displays_stale(
            &t(&[external, builtin]),
            &seen,
            &t(&[external, builtin])
        ));
    }

    /// The rule measures from the server's start, not from the moment Wine filled its display
    /// state, which nothing outside Wine tells ([`displays_stale`], "departs"). Both known
    /// consequences, as they are today, so that a rule which uses the history changes this test
    /// knowingly.
    #[test]
    fn displays_stale_measures_from_the_start_whatever_was_seen_since() {
        let (builtin, external) = (1, 5);
        // A warm host nobody asked about displays would be right after the unplug; the rule
        // cannot know that and calls it stale (the careful side).
        assert!(displays_stale(
            &t(&[external, builtin]),
            &[],
            &t(&[builtin])
        ));
        // The gap: unplugged and replugged in the server's first seconds. If Wine filled its
        // state in between, under the built-in panel, it is wrong now; the rule reads "fine".
        let seen = [t(&[builtin])];
        assert!(!displays_stale(
            &t(&[external, builtin]),
            &seen,
            &t(&[external, builtin])
        ));
        // The history is not consulted either way.
        assert_eq!(
            displays_stale(&t(&[builtin]), &seen, &t(&[external, builtin])),
            displays_stale(&t(&[builtin]), &[], &t(&[external, builtin]))
        );
    }

    #[test]
    fn since_start_is_unknown_without_a_reading() {
        let a = t(&[1]);
        let b = t(&[5, 1]);
        assert_eq!(
            since_start(Some(&a), &[], Some(&a)),
            DisplaysSinceStart::Same
        );
        assert_eq!(
            since_start(Some(&a), &[], Some(&b)),
            DisplaysSinceStart::Changed
        );
        // A reader without a window-server session (ssh, a launchd job, a session switched
        // away) reads `None`: never "every display is gone".
        assert_eq!(
            since_start(Some(&a), &[], None),
            DisplaysSinceStart::Unknown
        );
        assert_eq!(
            since_start(None, &[], Some(&a)),
            DisplaysSinceStart::Unknown
        );
        assert_eq!(since_start(None, &[], None), DisplaysSinceStart::Unknown);
    }

    #[test]
    fn the_history_keeps_each_other_topology_once_and_is_bounded() {
        let a = t(&[1]);
        let mut seen = Vec::new();
        assert!(!note_seen(Some(&a), &mut seen, &a), "the start's own");
        assert!(note_seen(Some(&a), &mut seen, &t(&[5, 1])));
        assert!(!note_seen(Some(&a), &mut seen, &t(&[5, 1])), "once");
        assert!(note_seen(Some(&a), &mut seen, &t(&[1, 5])));
        assert_eq!(seen, vec![t(&[5, 1]), t(&[1, 5])]);
        for id in 10..30 {
            note_seen(Some(&a), &mut seen, &t(&[id]));
        }
        assert_eq!(seen.len(), SEEN_MAX);
        assert_eq!(seen[0], t(&[5, 1]), "the oldest stay");
    }

    fn record(prefix: &PrefixId, server: ProcRef) -> ServerDisplayRecord {
        ServerDisplayRecord {
            schema: ServerDisplayRecord::SCHEMA,
            prefix: prefix.clone(),
            server,
            at_start: Some(t(&[5, 1])),
            seen: vec![t(&[1])],
            adopted: false,
        }
    }

    #[test]
    fn a_server_display_record_round_trips_and_only_matches_its_own_server() {
        let d = tempfile::tempdir().unwrap();
        let records = ServerDisplayRecords::beside(&d.path().join("journal/sessions"));
        assert_eq!(records.dir(), d.path().join("journal/servers"));
        let prefix = PrefixId::game("hello", "0a1b2c3d").unwrap();
        let server = ProcRef {
            pid: 4242,
            start_time: 1_700_000_000_000_000,
        };
        assert_eq!(records.get(&prefix, server), None, "no file");
        let r = record(&prefix, server);
        records.put(&r).unwrap();
        assert_eq!(records.get(&prefix, server), Some(r.clone()));
        // The same pid started at another time (reused), or another pid: not this server's.
        let reused = ProcRef {
            start_time: server.start_time + 5_000_000,
            ..server
        };
        assert_eq!(records.get(&prefix, reused), None);
        let other = ProcRef {
            pid: 4243,
            ..server
        };
        assert_eq!(records.get(&prefix, other), None);
        assert_eq!(records.read(&prefix), Some(r.clone()));
        // A torn file and a newer schema are no record.
        let file = records.dir().join(format!("{}.json", prefix.as_str()));
        std::fs::write(&file, b"{\"schema\": 1, \"pre").unwrap();
        assert_eq!(records.get(&prefix, server), None);
        let mut newer = serde_json::to_value(&r).unwrap();
        newer["schema"] = 2.into();
        std::fs::write(&file, serde_json::to_vec(&newer).unwrap()).unwrap();
        assert_eq!(records.get(&prefix, server), None);
        records.remove(&prefix).unwrap();
        records.remove(&prefix).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn server_display_records_of_dead_servers_are_pruned() {
        let d = tempfile::tempdir().unwrap();
        let records = ServerDisplayRecords::new(d.path().join("servers"));
        assert_eq!(records.prune(&|_| true).unwrap(), 0, "no directory yet");
        let live = PrefixId::game("live", "0a1b2c3d").unwrap();
        let dead = PrefixId::game("dead", "0a1b2c3d").unwrap();
        let at = |pid| ProcRef {
            pid,
            start_time: 1_700_000_000_000_000,
        };
        records.put(&record(&live, at(1))).unwrap();
        records.put(&record(&dead, at(2))).unwrap();
        std::fs::write(records.dir().join("torn.json"), b"{").unwrap();
        assert_eq!(records.prune(&|s| s.pid == 1).unwrap(), 2);
        assert!(records.read(&live).is_some());
        assert!(records.read(&dead).is_none());
        assert!(!records.dir().join("torn.json").exists());
    }

    #[test]
    fn set_displays_answers_what_was_set() {
        let s = SetDisplays::new(&[5, 1]);
        assert_eq!(s.topology(), Some(t(&[5, 1])));
        s.set(&[1]);
        assert_eq!(s.topology(), Some(t(&[1])));
        s.set(&[]);
        assert_eq!(s.topology(), None);
        assert!(s.poll() < SystemDisplays.poll());
    }
}
