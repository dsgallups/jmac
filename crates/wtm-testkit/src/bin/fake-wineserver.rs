//! `fake-wineserver`: imitates the runtime's `wineserver` for T1 tests (ARCHITECTURE §19). The
//! behaviour is in `wtm_testkit::fakewine`.
#![forbid(unsafe_code)]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(wtm_testkit::fakewine::wineserver_main(&args));
}
