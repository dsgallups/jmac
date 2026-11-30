//! `fake-wine`: imitates the runtime's `wine` for T1 tests (ARCHITECTURE §19). The behaviour is
//! in `wtm_testkit::fakewine`; see its docs for the script language and the prefix state.
#![forbid(unsafe_code)]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(wtm_testkit::fakewine::wine_main(&args));
}
