//! T1 for the watcher's exit path (MILESTONES WP-3.2 task 6, carried from WP-1.5): the window
//! probe runs beside the 25 ms exit poll, so a slow WindowServer answer (5.3 s was seen in a
//! fresh process under a full workspace run, contract-changes "WP-1.5" Core answer) never delays
//! the classification of the leader's exit (T8, ARCHITECTURE §7.4 step 10).

mod common;

use common::*;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use wtm_model::*;
use wtm_testkit::script::Script;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_slow_window_probe_never_delays_the_exit() {
    // Every window list takes 3 s in this test process.
    WINDOWS_DELAY_MS.store(3_000, Ordering::Relaxed);
    let w = World::new().await;
    let plan = w.plan(
        Script::new()
            .sleep_ms(300)
            .print("crashtest: dereferencing NULL (read)")
            .crash()
            .program(),
        quick_deadlines(),
    );
    let t0 = Instant::now();
    let p = w.sup.start(&plan, &w.io()).await.unwrap();
    let id = w.sup.session_of(p.pid).unwrap();
    let o = tokio::time::timeout(Duration::from_secs(60), w.sup.wait(&id))
        .await
        .expect("the session ended in time")
        .unwrap();
    assert!(matches!(o.outcome, Outcome::Crash { .. }), "{o:?}");
    // The first probe starts with the session and answers only after 3 s; the crash is
    // classified at the leader's exit (~0.3 s), not after the probe.
    assert!(
        o.elapsed_ms.0 < 2_000,
        "classified after {} ms: the window probe sat on the exit path",
        o.elapsed_ms.0
    );
    assert!(t0.elapsed() < Duration::from_secs(30));
    let r = w.sup.drain().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}
