//! The wrapper execs `$WTM_WINE_BIN/<argv0's name>` with `DYLD_FALLBACK_LIBRARY_PATH` restored
//! and argv0 kept (M4 contracts C12). The exec'd "runtime binary" is this test program itself
//! (not SIP protected, so the variable survives), which prints what it got.
#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::Command;

/// A new empty directory of this test (std only: the crate has no dependency, not even for
/// tests).
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "wtm-dyld-exec-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The child half: prints its argv0 and the variable, only when the parent asks.
#[test]
fn child_prints_what_it_got() {
    if std::env::var_os("WTM_DYLD_EXEC_TEST_CHILD").is_none() {
        return;
    }
    let argv0 = std::env::args().next().unwrap_or_default();
    println!("argv0={argv0}");
    println!(
        "dyld={}",
        std::env::var("DYLD_FALLBACK_LIBRARY_PATH").unwrap_or_else(|_| "(unset)".into())
    );
}

#[test]
fn the_wrapper_restores_dyld_and_keeps_argv0() {
    let tmp = scratch("exec");
    let bin = tmp.join("bin");
    let links = tmp.join("links");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&links).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), bin.join("wine")).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_wtm-dyld-exec"), links.join("wine")).unwrap();
    let run = |dyld: Option<&str>| {
        let mut c = Command::new(links.join("wine"));
        c.args(["--exact", "child_prints_what_it_got", "--nocapture"])
            .env("WTM_WINE_BIN", &bin)
            .env("WTM_DYLD_EXEC_TEST_CHILD", "1")
            .env("DYLD_FALLBACK_LIBRARY_PATH", "/stale");
        match dyld {
            Some(v) => c.env("WTM_DYLD_FALLBACK_LIBRARY_PATH", v),
            None => c.env_remove("WTM_DYLD_FALLBACK_LIBRARY_PATH"),
        };
        let out = c.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let out = run(Some("/rt/lib:/usr/lib"));
    assert!(out.contains("dyld=/rt/lib:/usr/lib"), "{out}");
    assert!(
        out.contains(&format!("argv0={}", links.join("wine").display())),
        "{out}"
    );
    let out = run(None);
    assert!(out.contains("dyld=(unset)"), "{out}");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn run_under_its_own_name_or_without_a_bin_it_refuses() {
    let out = Command::new(env!("CARGO_BIN_EXE_wtm-dyld-exec"))
        .arg("/usr/bin/true")
        .env("WTM_WINE_BIN", "/usr/bin")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let tmp = scratch("refuse");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_wtm-dyld-exec"), tmp.join("wine")).unwrap();
    let out = Command::new(tmp.join("wine"))
        .env_remove("WTM_WINE_BIN")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("WTM_WINE_BIN"));
    let _ = std::fs::remove_dir_all(&tmp);
}
