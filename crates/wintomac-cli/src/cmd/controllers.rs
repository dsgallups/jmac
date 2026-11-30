//! `wintomac controllers list | test [--seconds N] | raw-hid <pad> on|off|auto`.
//!
//! Owner: WP-4.5 (Team Platform). Pre-declared by Core in M4 Wave 0 (contracts E3, G3): the
//! handlers call the filled `CoreApi` methods (`services::controllers`) and print the keys frozen
//! in `docs/design/interfaces/cli.md` "controllers". `controllers test` exits 3 naming WP-1.5 on
//! a core without a supervisor (`CoreConfig::new`/`at`); otherwise it waits for the session's end
//! (or stops it gracefully after `--seconds`), then for the core's tail to finish (it drops the
//! sink after its last read of the session's log, bounded by [`TAIL_DONE_MAX`]), and prints every
//! event.

use super::run::outcome_code;
use super::{CmdResult, Done, count};
use crate::cli::ControllersCmd;
use crate::output::Report;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wintomac_core::CoreApi;
use wintomac_core::api::{InputEvent, InputSink, Pad, StopModeDto, raw_hid_key};
use wintomac_core::model::{CoreError, ErrorKind};

/// The longest `controllers test` waits after the session's end for the core's tail to drop the
/// sink (it reads the session's log every 100 ms and once more after the end).
const TAIL_DONE_MAX: Duration = Duration::from_secs(5);

/// The sink `controllers test` hands the core: it collects the events, and the core's tail drops
/// it (and so `_done`) after the last one.
struct Collect {
    events: Arc<Mutex<Vec<InputEvent>>>,
    _done: tokio::sync::oneshot::Sender<()>,
}

impl InputSink for Collect {
    fn input(&self, event: InputEvent) {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(event);
    }
}

fn pads(r: &mut Report, list: &[Pad]) {
    r.kv("count", count(list.len()));
    for (i, p) in list.iter().enumerate() {
        r.kv(format!("pad[{i}].id"), p.id.as_str())
            .kv(format!("pad[{i}].name"), p.name.as_str())
            .kv(format!("pad[{i}].seen_by_macos"), p.seen_by_macos)
            .kv(format!("pad[{i}].seen_by_wine"), p.seen_by_wine)
            .kv(format!("pad[{i}].duplicate"), p.duplicate)
            .kv(format!("pad[{i}].raw_hid"), p.raw_hid_key());
    }
}

pub(crate) async fn run(c: ControllersCmd, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match c {
        ControllersCmd::List => {
            let list = core.controllers_list().await?;
            pads(&mut r, &list);
        }
        ControllersCmd::Test { seconds } => {
            let events: Arc<Mutex<Vec<InputEvent>>> = Arc::default();
            let (done, tail_done) = tokio::sync::oneshot::channel::<()>();
            let sink: Arc<dyn InputSink> = Arc::new(Collect {
                events: events.clone(),
                _done: done,
            });
            let s = core.controllers_test(sink).await?;
            let wait = core.session_wait(s.session.clone());
            let x = match seconds {
                None => wait.await?,
                Some(secs) => {
                    match tokio::time::timeout(Duration::from_secs(u64::from(secs)), wait).await {
                        Ok(x) => x?,
                        Err(_) => {
                            // `--seconds`: a graceful stop lets the test program print its summary.
                            // A session that ended meanwhile (`Conflict`) needs no stop.
                            if let Err(e) = core
                                .session_stop(s.session.clone(), StopModeDto::Graceful)
                                .await
                                && e.kind != ErrorKind::Conflict
                            {
                                return Err(e);
                            }
                            core.session_wait(s.session.clone()).await?
                        }
                    }
                }
            };
            // The core's tail reads the session's log every 100 ms and once more after the end,
            // then drops the sink: every event has arrived once `tail_done` resolves (closed).
            let _ = tokio::time::timeout(TAIL_DONE_MAX, tail_done).await;
            let events = std::mem::take(&mut *events.lock().unwrap_or_else(|p| p.into_inner()));
            for (i, e) in events.iter().enumerate() {
                r.kv(format!("event[{i}]"), e.kind_key())
                    .kv(format!("event[{i}].pad"), e.pad.as_str())
                    .kv(format!("event[{i}].control"), e.control.as_str())
                    .kv(format!("event[{i}].value_milli"), e.value_milli);
            }
            r.kv("session", x.session.as_str())
                .kv("outcome", x.outcome.key());
            let code = outcome_code(&x.outcome);
            return Ok(Done::with_code(r, code, x.note.unwrap_or_default()));
        }
        ControllersCmd::RawHid { pad, value } => {
            let list = core
                .controllers_set_raw_hid(pad.clone(), value.into())
                .await?;
            let now = list.iter().find(|p| p.id == pad).ok_or_else(|| {
                CoreError::internal(format!("controller {pad} vanished from the list"))
            })?;
            r.kv("pad", pad.as_str())
                .kv("raw_hid", raw_hid_key(now.raw_hid));
        }
    }
    Ok(Done::ok(r))
}
