//! The one event bus (ARCHITECTURE §16.3): every job, session, library, Steam and artifact event
//! goes through an [`EventBus`] to its subscribers (the app's `Channel<CoreEvent>`, the CLI's
//! progress printer, tests).
//!
//! Progress coalescing (≤ 10 Hz per job) happens before the bus, in the `JobManager`, so the bus
//! itself forwards every event it gets, in order, to every subscriber.

use std::sync::{Arc, Mutex, MutexGuard};
use wtm_model::{CoreEvent, EventSink};

/// Identifies one subscription, for [`EventBus::remove`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubscriberId(u64);

#[derive(Default)]
struct Inner {
    sinks: Vec<(SubscriberId, Arc<dyn EventSink>)>,
    next: u64,
    /// The subscriber registered through `CoreApi::subscribe` (the UI); a re-subscribe replaces it.
    api: Option<SubscriberId>,
}

/// Fans events out to subscribers.
#[derive(Default)]
pub struct EventBus {
    inner: Mutex<Inner>,
}

impl EventBus {
    pub fn new() -> Arc<EventBus> {
        Arc::new(EventBus::default())
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding the lock leaves the list intact; keep serving it.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Adds a subscriber; it receives every event emitted from now on.
    pub fn add(&self, sink: Arc<dyn EventSink>) -> SubscriberId {
        let mut inner = self.lock();
        inner.next += 1;
        let id = SubscriberId(inner.next);
        inner.sinks.push((id, sink));
        id
    }

    /// Removes a subscriber (no-op if it is gone already).
    pub fn remove(&self, id: SubscriberId) {
        let mut inner = self.lock();
        inner.sinks.retain(|(i, _)| *i != id);
        if inner.api == Some(id) {
            inner.api = None;
        }
    }

    /// `CoreApi::subscribe` semantics: the UI is one client, and a re-subscribe (window reload
    /// after the WebView process died, §16.4) replaces its previous channel instead of adding to it.
    pub fn replace_api_subscriber(&self, sink: Arc<dyn EventSink>) -> SubscriberId {
        let mut inner = self.lock();
        if let Some(old) = inner.api.take() {
            inner.sinks.retain(|(i, _)| *i != old);
        }
        inner.next += 1;
        let id = SubscriberId(inner.next);
        inner.sinks.push((id, sink));
        inner.api = Some(id);
        id
    }

    pub fn subscriber_count(&self) -> usize {
        self.lock().sinks.len()
    }

    /// Sends `event` to every subscriber. Sinks are called outside the lock, so a sink may
    /// subscribe or emit without deadlocking.
    pub fn emit(&self, event: CoreEvent) {
        let sinks: Vec<Arc<dyn EventSink>> =
            self.lock().sinks.iter().map(|(_, s)| s.clone()).collect();
        for s in sinks {
            s.emit(event.clone());
        }
    }
}

impl EventSink for EventBus {
    fn emit(&self, event: CoreEvent) {
        EventBus::emit(self, event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{GameId, LibraryEvent, SteamEvent};

    fn collector() -> (Arc<Mutex<Vec<CoreEvent>>>, Arc<dyn EventSink>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        (
            seen,
            Arc::new(move |e: CoreEvent| s2.lock().unwrap().push(e)),
        )
    }

    #[test]
    fn bus_fans_out_in_order_and_removes() {
        let bus = EventBus::new();
        let (a, sa) = collector();
        let (b, sb) = collector();
        let ia = bus.add(sa);
        bus.add(sb);
        bus.emit(CoreEvent::Steam(SteamEvent::QrRotated));
        bus.remove(ia);
        bus.emit(CoreEvent::Library(LibraryEvent::ArtReady {
            id: GameId::steam(1),
        }));
        assert_eq!(a.lock().unwrap().len(), 1);
        assert_eq!(b.lock().unwrap().len(), 2);
        assert!(matches!(b.lock().unwrap()[1], CoreEvent::Library(_)));
    }

    #[test]
    fn bus_api_resubscribe_replaces_the_previous_channel() {
        let bus = EventBus::new();
        let (cli, scli) = collector();
        bus.add(scli);
        let (old, sold) = collector();
        let (new, snew) = collector();
        bus.replace_api_subscriber(sold);
        bus.replace_api_subscriber(snew);
        assert_eq!(bus.subscriber_count(), 2);
        bus.emit(CoreEvent::Steam(SteamEvent::NeedsReauth));
        assert_eq!(old.lock().unwrap().len(), 0);
        assert_eq!(new.lock().unwrap().len(), 1);
        assert_eq!(cli.lock().unwrap().len(), 1, "non-API subscribers stay");
    }

    #[test]
    fn bus_sink_may_reenter_the_bus() {
        let bus = EventBus::new();
        let b2 = bus.clone();
        let count = Arc::new(Mutex::new(0));
        let c2 = count.clone();
        bus.add(Arc::new(move |_e: CoreEvent| {
            *c2.lock().unwrap() += 1;
            // Re-entrancy: subscribing from inside a sink must not deadlock.
            b2.add(Arc::new(|_e: CoreEvent| {}));
        }));
        bus.emit(CoreEvent::Steam(SteamEvent::QrRotated));
        assert_eq!(*count.lock().unwrap(), 1);
        assert_eq!(bus.subscriber_count(), 2);
    }
}
