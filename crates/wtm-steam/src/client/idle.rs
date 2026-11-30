//! The lazy client and its idle stop (ARCHITECTURE §12.2 steps 9 and 12, T10).
//!
//! - **[`LazyClient`]**: the Steam prefix is provisioned at the first game that needs it, not at
//!   sign-in (job `SteamProvisionClient`). Its `ensure_ready` provisions an absent client first
//!   (pre-fetch, `SteamSetup /S`, the pinned bootstrap; no login is shown by provisioning), then
//!   starts it as [`super::SteamClient`] does: `-silent`, or Valve's window for the user's one
//!   login when `show_login`. A provisioning that fails leaves the client absent or broken, and
//!   the next call tries again.
//! - **[`IdleStop`]**: the client starts on demand and stops after `timeout` (10 min by default,
//!   `Settings.steam_client_idle_timeout_min`, 1 min for the M3 demo) with no Steamworks session
//!   running in the Steam prefix and no launch on its way there. Only a *ready* client counts as
//!   idle: a client showing Valve's login window (the user is signing in) or starting is left
//!   alone. A session resets the timer; a stop that fails is retried at the next tick.
//! - **[`stop_if_idle`]**: nothing watches the client once the app has quit or a CLI `run` has
//!   ended, so those processes apply the same rule once on their way out. The rule itself leaves
//!   a starting client alone; before it runs, the core cancels the starts that process has in
//!   flight (a speculative warm's, a Play's at the Steam gate: `wintomac-core`'s
//!   `services/steam/manage.rs`, decision 25 (b)), and a cancelled start stops the client it
//!   started.

use async_trait::async_trait;
use std::sync::Arc;
use std::time::Duration;
use wtm_model::{
    CancellationToken, CoreError, CoreEvent, JobCx, SteamClientHost, SteamClientState, SteamEvent,
};

/// Provisions the Steam client (the product's is [`super::SteamClient::provision`]).
#[async_trait]
pub trait Provisioner: Send + Sync {
    /// Provisions a fresh client; the state it reached (the client is stopped afterwards).
    async fn provision(&self, cx: &JobCx) -> Result<SteamClientState, CoreError>;
}

#[async_trait]
impl Provisioner for super::SteamClient {
    async fn provision(&self, cx: &JobCx) -> Result<SteamClientState, CoreError> {
        super::SteamClient::provision(self, &super::ProvisionRequest::default(), cx)
            .await
            .map(|r| r.reached)
    }
}

/// A `SteamClientHost` that provisions an absent client before starting it.
pub struct LazyClient {
    host: Arc<dyn SteamClientHost>,
    provisioner: Arc<dyn Provisioner>,
    /// One provisioning at a time in this process.
    gate: tokio::sync::Mutex<()>,
}

impl LazyClient {
    pub fn new(host: Arc<dyn SteamClientHost>, provisioner: Arc<dyn Provisioner>) -> LazyClient {
        LazyClient {
            host,
            provisioner,
            gate: tokio::sync::Mutex::new(()),
        }
    }

    /// The product's: one [`super::SteamClient`] as both.
    pub fn of(client: Arc<super::SteamClient>) -> LazyClient {
        LazyClient::new(client.clone(), client)
    }
}

#[async_trait]
impl SteamClientHost for LazyClient {
    async fn state(&self) -> SteamClientState {
        self.host.state().await
    }

    async fn ensure_ready(&self, show_login: bool, cx: &JobCx) -> Result<(), CoreError> {
        cx.check_cancelled()?;
        if self.host.state().await == SteamClientState::Absent {
            let _g = self.gate.lock().await;
            // Another caller may have provisioned it while this one waited.
            if self.host.state().await == SteamClientState::Absent {
                cx.events.emit(CoreEvent::Steam(SteamEvent::ClientState {
                    state: SteamClientState::Starting,
                }));
                let reached = self.provisioner.provision(cx).await?;
                tracing::info!(reached = reached.key(), "the Steam client was provisioned");
            }
        }
        self.host.ensure_ready(show_login, cx).await
    }
}

/// What the idle stop watches and stops.
#[async_trait]
pub trait IdleTarget: Send + Sync {
    async fn state(&self) -> SteamClientState;
    async fn stop(&self) -> Result<(), CoreError>;
}

#[async_trait]
impl IdleTarget for super::SteamClient {
    async fn state(&self) -> SteamClientState {
        SteamClientHost::state(self).await
    }

    async fn stop(&self) -> Result<(), CoreError> {
        super::SteamClient::stop_by(self, super::stop_by::IDLE, &JobCx::detached())
            .await
            .map(|_| ())
    }
}

/// The idle policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleStop {
    /// Stop after this long with no Steamworks session (`0` never stops).
    pub timeout: Duration,
    /// How often to look.
    pub tick: Duration,
}

impl IdleStop {
    /// `minutes` from the settings (`steam_client_idle_timeout_min`); ticks at a quarter of it,
    /// between 5 s and 30 s.
    pub fn minutes(minutes: u32) -> IdleStop {
        let timeout = Duration::from_secs(u64::from(minutes) * 60);
        let tick = (timeout / 4).clamp(Duration::from_secs(5), Duration::from_secs(30));
        IdleStop { timeout, tick }
    }

    /// Watches `target` until `cancel`: stops it once it has been ready with no session for
    /// `timeout`. `sessions()` counts the live sessions in the Steam prefix and a launch that holds
    /// its launch slot, which has no journal row yet. Returns how many times it stopped the
    /// client.
    pub async fn watch(
        self,
        target: Arc<dyn IdleTarget>,
        sessions: Arc<dyn Fn() -> usize + Send + Sync>,
        cancel: CancellationToken,
    ) -> u32 {
        let mut stops = 0;
        if self.timeout.is_zero() {
            cancel.cancelled().await;
            return stops;
        }
        let mut idle_since: Option<tokio::time::Instant> = None;
        loop {
            tokio::select! {
                () = cancel.cancelled() => return stops,
                () = tokio::time::sleep(self.tick) => {}
            }
            let ready = target.state().await == SteamClientState::Ready;
            if !ready || sessions() > 0 {
                idle_since = None;
                continue;
            }
            let now = tokio::time::Instant::now();
            let since = *idle_since.get_or_insert(now);
            if now.duration_since(since) >= self.timeout {
                match target.stop().await {
                    Ok(()) => {
                        tracing::info!(
                            idle_s = self.timeout.as_secs(),
                            "stopped the idle Steam client"
                        );
                        stops += 1;
                        idle_since = None;
                    }
                    Err(e) => tracing::warn!(error = %e, "could not stop the idle Steam client"),
                }
            }
        }
    }
}

/// The idle rule once, for a process about to end, whose watch cannot wait out the timeout: a
/// ready client with no session and no launch on its way stops now. A login window or a client
/// still starting is left alone, as [`IdleStop::watch`] leaves it (the core cancels its own starts
/// first, see the module docs). Returns whether it stopped one.
pub async fn stop_if_idle(
    target: &dyn IdleTarget,
    sessions: &(dyn Fn() -> usize + Send + Sync),
) -> Result<bool, CoreError> {
    if target.state().await != SteamClientState::Ready || sessions() > 0 {
        return Ok(false);
    }
    target.stop().await?;
    tracing::info!("stopped the idle Steam client at the end of this process");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use wtm_testkit::fakes::FakeSteamClientHost;

    struct Prov {
        host: Arc<FakeSteamClientHost>,
        calls: AtomicU32,
        fail: bool,
    }

    #[async_trait]
    impl Provisioner for Prov {
        async fn provision(&self, _cx: &JobCx) -> Result<SteamClientState, CoreError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if self.fail {
                return Err(CoreError::network("the client's packages did not arrive"));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            // A fresh prefix stops at Valve's login window; provisioning stops the client.
            self.host.set_state(SteamClientState::Stopped);
            Ok(SteamClientState::NeedsLogin)
        }
    }

    #[tokio::test]
    async fn client_lazy_provisions_once_then_starts() {
        let host = Arc::new(FakeSteamClientHost::new(SteamClientState::Absent, true));
        let prov = Arc::new(Prov {
            host: host.clone(),
            calls: AtomicU32::new(0),
            fail: false,
        });
        let lazy = Arc::new(LazyClient::new(host.clone(), prov.clone()));
        let (c1, c2) = (JobCx::detached(), JobCx::detached());
        let (a, b) = tokio::join!(lazy.ensure_ready(false, &c1), lazy.ensure_ready(false, &c2));
        a.unwrap();
        b.unwrap();
        assert_eq!(prov.calls.load(Ordering::Relaxed), 1, "provisioned once");
        assert_eq!(lazy.state().await, SteamClientState::Ready);
        // Ready already: neither provisions nor starts again.
        let starts = host.starts();
        lazy.ensure_ready(false, &JobCx::detached()).await.unwrap();
        assert_eq!(host.starts(), starts);
    }

    #[tokio::test]
    async fn client_lazy_keeps_the_login_rule_and_fails_without_provisioning() {
        // Provisioned, but the user never logged in: no window without `show_login`.
        let host = Arc::new(FakeSteamClientHost::new(SteamClientState::Absent, false));
        let prov = Arc::new(Prov {
            host: host.clone(),
            calls: AtomicU32::new(0),
            fail: false,
        });
        let lazy = LazyClient::new(host.clone(), prov);
        let e = lazy
            .ensure_ready(false, &JobCx::detached())
            .await
            .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NeedsUserAction);

        let host = Arc::new(FakeSteamClientHost::new(SteamClientState::Absent, true));
        let failing = Arc::new(Prov {
            host: host.clone(),
            calls: AtomicU32::new(0),
            fail: true,
        });
        let lazy = LazyClient::new(host.clone(), failing.clone());
        assert!(lazy.ensure_ready(false, &JobCx::detached()).await.is_err());
        assert_eq!(lazy.state().await, SteamClientState::Absent);
        assert!(lazy.ensure_ready(false, &JobCx::detached()).await.is_err());
        assert_eq!(failing.calls.load(Ordering::Relaxed), 2, "tried again");
        let cx = JobCx::detached();
        cx.cancel.cancel();
        assert!(
            lazy.ensure_ready(true, &cx)
                .await
                .unwrap_err()
                .is_cancellation()
        );
    }

    struct Target {
        state: Mutex<SteamClientState>,
        stops: AtomicU32,
        fail_first: AtomicU32,
    }

    #[async_trait]
    impl IdleTarget for Target {
        async fn state(&self) -> SteamClientState {
            *self.state.lock().unwrap()
        }
        async fn stop(&self) -> Result<(), CoreError> {
            if self.fail_first.load(Ordering::Relaxed) > 0 {
                self.fail_first.fetch_sub(1, Ordering::Relaxed);
                return Err(CoreError::busy("stop failed"));
            }
            self.stops.fetch_add(1, Ordering::Relaxed);
            *self.state.lock().unwrap() = SteamClientState::Stopped;
            Ok(())
        }
    }

    fn target(s: SteamClientState) -> Arc<Target> {
        Arc::new(Target {
            state: Mutex::new(s),
            stops: AtomicU32::new(0),
            fail_first: AtomicU32::new(0),
        })
    }

    /// A process on its way out applies the same rule at once: only a ready client, and only with
    /// no session and no launch on its way.
    #[tokio::test]
    async fn client_idle_stop_at_a_process_end_keeps_the_watchs_rule() {
        let none: &(dyn Fn() -> usize + Send + Sync) = &|| 0;
        let one: &(dyn Fn() -> usize + Send + Sync) = &|| 1;
        let t = target(SteamClientState::Ready);
        assert!(!stop_if_idle(t.as_ref(), one).await.unwrap(), "a session");
        assert_eq!(t.stops.load(Ordering::Relaxed), 0);
        assert!(stop_if_idle(t.as_ref(), none).await.unwrap());
        assert_eq!(t.stops.load(Ordering::Relaxed), 1);
        for state in [
            SteamClientState::NeedsLogin,
            SteamClientState::Starting,
            SteamClientState::Stopped,
        ] {
            let t = target(state);
            assert!(!stop_if_idle(t.as_ref(), none).await.unwrap(), "{state:?}");
            assert_eq!(t.stops.load(Ordering::Relaxed), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn client_idle_stop_after_the_timeout_with_no_session() {
        let t = target(SteamClientState::Ready);
        let live = Arc::new(AtomicUsize::new(1));
        let l2 = live.clone();
        let cancel = CancellationToken::new();
        let policy = IdleStop::minutes(1);
        assert_eq!(policy.tick, Duration::from_secs(15));
        let task = tokio::spawn(policy.watch(
            t.clone(),
            Arc::new(move || l2.load(Ordering::Relaxed)),
            cancel.clone(),
        ));
        // A session runs for 5 min: never stopped.
        tokio::time::sleep(Duration::from_secs(300)).await;
        assert_eq!(t.stops.load(Ordering::Relaxed), 0);
        // The session ends: stopped about a minute later, not before.
        live.store(0, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(50)).await;
        assert_eq!(t.stops.load(Ordering::Relaxed), 0);
        tokio::time::sleep(Duration::from_secs(40)).await;
        assert_eq!(t.stops.load(Ordering::Relaxed), 1);
        assert_eq!(*t.state.lock().unwrap(), SteamClientState::Stopped);
        // Stopped stays stopped.
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert_eq!(t.stops.load(Ordering::Relaxed), 1);
        cancel.cancel();
        assert_eq!(task.await.unwrap(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn client_idle_stop_spares_a_login_in_progress_and_retries_a_failed_stop() {
        let t = target(SteamClientState::NeedsLogin);
        t.fail_first.store(1, Ordering::Relaxed);
        let cancel = CancellationToken::new();
        let task =
            tokio::spawn(IdleStop::minutes(1).watch(t.clone(), Arc::new(|| 0), cancel.clone()));
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert_eq!(t.stops.load(Ordering::Relaxed), 0, "the user is signing in");
        *t.state.lock().unwrap() = SteamClientState::Ready;
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(
            t.stops.load(Ordering::Relaxed),
            1,
            "failed once, stopped at the next tick"
        );
        cancel.cancel();
        task.await.unwrap();
        // 0 minutes: never stops.
        let t = target(SteamClientState::Ready);
        let cancel = CancellationToken::new();
        let task =
            tokio::spawn(IdleStop::minutes(0).watch(t.clone(), Arc::new(|| 0), cancel.clone()));
        tokio::time::sleep(Duration::from_secs(3600)).await;
        cancel.cancel();
        assert_eq!(task.await.unwrap(), 0);
    }
}
