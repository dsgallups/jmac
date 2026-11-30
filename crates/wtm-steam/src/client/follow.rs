//! Following a client that was reported on its way somewhere (ARCHITECTURE §12.2 step 12).
//!
//! A state read without a run of one's own (`SteamClient::status`, the core's `steam status`) is
//! a moment's: needs login, starting or updating. A client that then logs on, because the user
//! signed in in Valve's window or a remembered login finished after the read, or that stops,
//! raises no event of its own, and the UI reduces `SteamEvent::ClientState`. So a read that
//! caught the client on its way left the game page's "needs you to sign in" card up after the
//! client had logged on (M4.5, 2026-11-28). [`follow`] looks again until the client settles
//! (ready, stopped, absent, broken), emitting each new state it sees on the way.
//!
//! It reads files and the process probe only (`SteamClientHost::state`): it never starts Wine,
//! so a short-lived process that ends while it follows leaves nothing behind. The saved
//! `user.reg` lags a live logon until Wine's next periodic save, and the files show such a client
//! as starting until then (a logon logged after the login window, `health::login_window_waiting`).
//!
//! It never announces "needs login": a remembered login shows Valve's window for about a second,
//! and a look in that second would read as needing the user. The client's starts say so when
//! the user must act.
//!
//! Nor does it contradict the process's own starts ([`Reported`], the review of
//! fix/m45-steam-autologin, item 4): a start that finds or brings the client ready says so
//! (`ClientState { Ready }`), and a follow's next look, from files that lag the live client,
//! could read it as starting again. So the follow ends once the process reported the client
//! ready, and emits no state on the way (starting, updating) while a start is in flight, which
//! reports its own outcome. Its caller ends it with the process (`cancel`: the core passes the
//! cancel its quit gives the client starts), also in the middle of a look.
//!
//! Owner: WP-1.8b (Team Steam B).

use std::time::Duration;
use wtm_model::{
    CancellationToken, CoreEvent, EventSink, SteamClientHost, SteamClientState, SteamEvent,
};

/// How [`follow`] looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FollowTimings {
    /// Between two looks (a start asks the registry as often, `ClientTimings::reg_poll`).
    pub poll: Duration,
    /// How long it follows at most: as long as a start waits for the user's login
    /// (`ClientTimings::login_wait`).
    pub bound: Duration,
}

impl Default for FollowTimings {
    fn default() -> FollowTimings {
        FollowTimings {
            poll: Duration::from_secs(2),
            bound: Duration::from_secs(600),
        }
    }
}

/// A state the client is on its way out of: needs login (the user signs in in Valve's window),
/// starting, updating.
pub fn unsettled(s: SteamClientState) -> bool {
    matches!(
        s,
        SteamClientState::NeedsLogin | SteamClientState::Starting | SteamClientState::Updating
    )
}

/// What else in the process reports the client's state while [`follow`] looks (see the module
/// docs).
pub trait Reported: Send + Sync {
    /// The process reported the client ready since the follow began (a start's
    /// `ClientState { Ready }`): the follow ends, since its next look could only repeat that or,
    /// from files that lag the live client, contradict it.
    fn ready(&self) -> bool;

    /// A start of the process's is in flight: it reports its own outcome, so the follow emits no
    /// state on the way (starting, updating) meanwhile.
    fn starting(&self) -> bool;
}

/// A process with no reports of its own besides the follow's.
#[derive(Debug, Clone, Copy, Default)]
pub struct Alone;

impl Reported for Alone {
    fn ready(&self) -> bool {
        false
    }

    fn starting(&self) -> bool {
        false
    }
}

/// Follows a client reported `from` (see the module docs): looks every `poll`, emits
/// `SteamEvent::ClientState` for each state it sees that differs from the last one reported
/// (never `NeedsLogin`, and no state on the way while `others` has a start in flight), and
/// returns the settled state once it sees one. `None` when `from` was settled already, `bound`
/// ran out first, `others` reported the client ready, or `cancel` came (also during a look).
pub async fn follow(
    target: &dyn SteamClientHost,
    from: SteamClientState,
    events: &dyn EventSink,
    others: &dyn Reported,
    t: FollowTimings,
    cancel: &CancellationToken,
) -> Option<SteamClientState> {
    if !unsettled(from) {
        return None;
    }
    let t0 = tokio::time::Instant::now();
    let mut last = from;
    loop {
        tokio::select! {
            () = cancel.cancelled() => return None,
            () = tokio::time::sleep(t.poll) => {}
        }
        if t0.elapsed() >= t.bound || others.ready() {
            return None;
        }
        let now = tokio::select! {
            () = cancel.cancelled() => return None,
            now = target.state() => now,
        };
        // A start reported the client ready while this looked: its report stands.
        if others.ready() {
            return None;
        }
        let quiet = unsettled(now) && others.starting();
        if now != last && now != SteamClientState::NeedsLogin && !quiet {
            events.emit(CoreEvent::Steam(SteamEvent::ClientState { state: now }));
            last = now;
        }
        if !unsettled(now) {
            return Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use wtm_testkit::fakes::{FakeSteamClientHost, RecordingSink};

    fn states(sink: &RecordingSink) -> Vec<SteamClientState> {
        sink.events()
            .into_iter()
            .filter_map(|e| match e {
                CoreEvent::Steam(SteamEvent::ClientState { state }) => Some(state),
                _ => None,
            })
            .collect()
    }

    fn spawn_follow(
        host: Arc<FakeSteamClientHost>,
        from: SteamClientState,
        sink: Arc<RecordingSink>,
    ) -> tokio::task::JoinHandle<Option<SteamClientState>> {
        tokio::spawn(async move {
            follow(
                host.as_ref(),
                from,
                sink.as_ref(),
                &Alone,
                FollowTimings::default(),
                &CancellationToken::new(),
            )
            .await
        })
    }

    /// The user signs in in Valve's window (or a remembered login finishes) after a read said
    /// "needs login": nothing while the window waits, then each state on the way, ending ready.
    #[tokio::test(start_paused = true)]
    async fn client_follow_reports_the_client_logging_on_after_a_needs_login_read() {
        use SteamClientState as S;
        let host = Arc::new(FakeSteamClientHost::new(S::NeedsLogin, true));
        let sink = RecordingSink::new();
        let task = spawn_follow(host.clone(), S::NeedsLogin, sink.clone());
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(states(&sink).is_empty(), "the user is signing in");
        // Logged on: the files show a logon after the window before Wine saves `user.reg`.
        host.set_state(S::Starting);
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(states(&sink), [S::Starting], "the card can go at once");
        host.set_state(S::Ready);
        assert_eq!(task.await.unwrap(), Some(S::Ready));
        assert_eq!(states(&sink), [S::Starting, S::Ready]);
    }

    /// A look in the second a remembered login shows Valve's window is never announced as
    /// "needs login"; a client that stops is reported stopped; one that never settles is let go
    /// at the bound; a settled report needs no follow; a cancel ends it.
    #[tokio::test(start_paused = true)]
    async fn client_follow_never_announces_a_login_window_and_gives_up_at_its_bound() {
        use SteamClientState as S;
        let t = FollowTimings::default();
        let cancel = CancellationToken::new();
        let host = Arc::new(FakeSteamClientHost::new(S::Starting, true));
        let sink = RecordingSink::new();
        let task = spawn_follow(host.clone(), S::Starting, sink.clone());
        host.set_state(S::NeedsLogin);
        tokio::time::sleep(Duration::from_secs(5)).await;
        host.set_state(S::Stopped);
        assert_eq!(task.await.unwrap(), Some(S::Stopped));
        assert_eq!(states(&sink), [S::Stopped]);

        let waiting = Arc::new(FakeSteamClientHost::new(S::NeedsLogin, false));
        let sink = RecordingSink::new();
        let t0 = tokio::time::Instant::now();
        let r = follow(
            waiting.as_ref(),
            S::NeedsLogin,
            sink.as_ref(),
            &Alone,
            t,
            &cancel,
        )
        .await;
        assert_eq!(r, None);
        assert!(t0.elapsed() >= t.bound);
        for settled in [S::Ready, S::Stopped, S::Absent, S::Broken] {
            assert_eq!(
                follow(waiting.as_ref(), settled, sink.as_ref(), &Alone, t, &cancel).await,
                None
            );
        }
        let gone = CancellationToken::new();
        gone.cancel();
        assert_eq!(
            follow(
                waiting.as_ref(),
                S::NeedsLogin,
                sink.as_ref(),
                &Alone,
                t,
                &gone
            )
            .await,
            None
        );
        assert!(states(&sink).is_empty());
    }

    /// The process's other reports, as a test sets them; a start's report of ready goes to the
    /// follow's sink as the core's bus would carry it.
    #[derive(Default)]
    struct Others {
        ready: std::sync::atomic::AtomicBool,
        starting: std::sync::atomic::AtomicBool,
    }

    impl Others {
        fn start(&self, on: bool) {
            self.starting.store(on, std::sync::atomic::Ordering::SeqCst);
        }

        fn report_ready(&self, sink: &RecordingSink) {
            sink.emit(CoreEvent::Steam(SteamEvent::ClientState {
                state: SteamClientState::Ready,
            }));
            self.ready.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    impl Reported for Others {
        fn ready(&self) -> bool {
            self.ready.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn starting(&self) -> bool {
            self.starting.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// Item 4 of the review of fix/m45-steam-autologin: a Play's start that brings the client
    /// ready while a status's follow looks says so itself, and the follow, whose files still say
    /// starting (Wine has not saved `user.reg`), never emits a state after that ready: nothing on
    /// the way while the start is in flight, and the follow ends once the client was reported
    /// ready. Without a start, the follow's own starting comes first and the start's ready last.
    #[tokio::test(start_paused = true)]
    async fn client_follow_never_reports_a_state_on_the_way_after_a_start_said_ready() {
        use SteamClientState as S;
        let t = FollowTimings::default();
        let run = |host: Arc<FakeSteamClientHost>, sink: Arc<RecordingSink>, o: Arc<Others>| {
            tokio::spawn(async move {
                follow(
                    host.as_ref(),
                    S::NeedsLogin,
                    sink.as_ref(),
                    o.as_ref(),
                    t,
                    &CancellationToken::new(),
                )
                .await
            })
        };
        // A start in flight: the files' starting is not emitted, and the start's ready ends it.
        let host = Arc::new(FakeSteamClientHost::new(S::NeedsLogin, true));
        let (sink, others) = (RecordingSink::new(), Arc::new(Others::default()));
        let task = run(host.clone(), sink.clone(), others.clone());
        others.start(true);
        host.set_state(S::Starting);
        tokio::time::sleep(t.poll * 5).await;
        assert!(
            states(&sink).is_empty(),
            "the start reports its own outcome"
        );
        others.report_ready(&sink);
        others.start(false);
        assert_eq!(task.await.unwrap(), None);
        assert_eq!(states(&sink), [S::Ready]);

        // No start yet: the follow says starting; then a start says ready, and the follow, whose
        // files still say starting, says nothing more.
        let host = Arc::new(FakeSteamClientHost::new(S::NeedsLogin, true));
        let (sink, others) = (RecordingSink::new(), Arc::new(Others::default()));
        let task = run(host.clone(), sink.clone(), others.clone());
        host.set_state(S::Starting);
        tokio::time::sleep(t.poll * 2).await;
        assert_eq!(states(&sink), [S::Starting]);
        others.start(true);
        others.report_ready(&sink);
        others.start(false);
        tokio::time::sleep(t.poll * 5).await;
        assert_eq!(task.await.unwrap(), None);
        assert_eq!(
            states(&sink),
            [S::Starting, S::Ready],
            "ready is the last word"
        );

        // A settled state the files show while a start is in flight is still the follow's to say.
        let host = Arc::new(FakeSteamClientHost::new(S::NeedsLogin, true));
        let (sink, others) = (RecordingSink::new(), Arc::new(Others::default()));
        others.start(true);
        let task = run(host.clone(), sink.clone(), others.clone());
        host.set_state(S::Stopped);
        assert_eq!(task.await.unwrap(), Some(S::Stopped));
        assert_eq!(states(&sink), [S::Stopped]);
    }

    /// A look that hangs (a host whose state read never answers) still ends at the cancel, so
    /// the follow ends when the process's quit begins (item 3 of the same review).
    #[tokio::test(start_paused = true)]
    async fn client_follow_ends_at_the_cancel_in_the_middle_of_a_look() {
        struct Hangs;
        #[wtm_model::async_trait]
        impl SteamClientHost for Hangs {
            async fn state(&self) -> SteamClientState {
                std::future::pending().await
            }
            async fn ensure_ready(
                &self,
                _show_login: bool,
                _cx: &wtm_model::JobCx,
            ) -> Result<(), wtm_model::CoreError> {
                std::future::pending().await
            }
        }
        let t = FollowTimings::default();
        let (sink, cancel) = (RecordingSink::new(), CancellationToken::new());
        let task = {
            let (sink, cancel) = (sink.clone(), cancel.clone());
            tokio::spawn(async move {
                follow(
                    &Hangs,
                    SteamClientState::Starting,
                    sink.as_ref(),
                    &Alone,
                    t,
                    &cancel,
                )
                .await
            })
        };
        tokio::time::sleep(t.poll * 3).await;
        assert!(!task.is_finished(), "the look hangs");
        let t0 = tokio::time::Instant::now();
        cancel.cancel();
        assert_eq!(task.await.unwrap(), None);
        assert!(t0.elapsed() < t.poll, "it did not wait for the look");
        assert!(states(&sink).is_empty());
    }
}
