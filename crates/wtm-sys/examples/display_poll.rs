//! Prints the display topology ([`wtm_sys::display::online_topology`]) whenever it changes, read
//! from a plain thread of a process that runs no run loop: what the supervisor's reads are
//! (fix/m45-display-change; ARCHITECTURE §7.2 "Displays"). Display ids only, never a name.
//!
//! `cargo run -p wtm-sys --example display_poll -- [seconds] [poll_ms]`

use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let secs: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(30);
    let poll: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(250);
    let reader = std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut last = None;
        let mut changes = 0u32;
        while t0.elapsed() < Duration::from_secs(secs) {
            let now = wtm_sys::display::online_topology();
            if last.as_ref() != Some(&now) {
                println!("t_ms={} topology={now:?}", t0.elapsed().as_millis());
                changes += u32::from(last.is_some());
                last = Some(now);
            }
            std::thread::sleep(Duration::from_millis(poll));
        }
        println!("changes={changes}");
    });
    let _ = reader.join();
}
