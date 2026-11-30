// Drop local symbols at link time: cargo's `strip = true` leaves ~700 local symbols on macOS
// (about 86 KB of __LINKEDIT in this binary). Equivalent to running `/usr/bin/strip -x` afterwards.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-x");
    }
}
