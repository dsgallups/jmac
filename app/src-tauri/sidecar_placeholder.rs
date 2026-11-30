//! Sidecar placeholders, and what a debug build leaves beside the app's binary. A module of
//! `build.rs`, and std-only: `tests/sidecar_placeholder.rs` and `xtask` compile it as well
//! (`cargo xtask check`'s `sidecars` step reads placeholders with [`is_placeholder`], and the
//! tests below run with xtask's, so `cargo nextest run` runs them; the app is not a default
//! member).
//!
//! tauri-build copies every `externalBin` beside the app's binary (`target/<profile>/<name>`:
//! it removes what is there first). That is also where cargo puts the workspace's own binaries,
//! and every sidecar is one. The core runs `wtm-dyld-exec` from beside its own binary
//! (`wiring::dyld_exec_path`), so what a debug compile of the app leaves there is what
//! `target/debug/wintomac` runs every winetricks verb through.
//!
//! What [`around`] makes of a debug build:
//! - **A placeholder never leaves `binaries/`.** A placeholder copy is removed, so the core finds
//!   no wrapper and says so instead of running a script that exits 127.
//! - **The binary cargo built stays.** Neither a placeholder nor a real sidecar (a release build
//!   of whatever source `build:sidecars` last saw) replaces it: it is kept while tauri-build
//!   runs and put back afterwards.
//! - **A real sidecar lands only where cargo built nothing**, and follows `binaries/` from then
//!   on: the copy tauri-build left is remembered, so the next build knows it from a binary cargo
//!   built and lets the new copy replace it.
//! - **A failed build changes none of this**: everything is put back whether tauri-build
//!   returns, fails or panics. A build that was killed in between leaves the kept binary where
//!   the next build finds it and puts it back.
//!
//! What is kept and remembered is in [`STATE_DIR`] beside the binaries, not in `OUT_DIR`: the
//! app's build script runs with an `OUT_DIR` of its own for `cargo check`, for clippy and for
//! the tests, and all of them copy to the same place.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// First line of every placeholder; release builds refuse a file that starts with it.
pub const MARKER: &str = "#!/bin/sh\n# wintomac sidecar placeholder";

/// Whether `path` is a file that starts with [`MARKER`].
pub fn is_placeholder(path: &Path) -> bool {
    let mut head = vec![0; MARKER.len()];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok_and(|()| head == MARKER.as_bytes())
}

/// Where tauri-build copies every `externalBin`, and cargo puts the workspace's binaries: the
/// parent of the `build` directory above `OUT_DIR` (tauri-build's own rule).
pub fn beside_the_binary(out_dir: &Path) -> Option<&Path> {
    out_dir
        .ancestors()
        .find(|d| d.file_name().is_some_and(|n| n == "build"))
        .and_then(Path::parent)
}

/// In `target/<profile>`: what [`around`] keeps and remembers, `<name>.kept` and
/// `<name>.copied`.
pub const STATE_DIR: &str = ".wintomac-app-sidecars";

/// One `externalBin` of a debug build.
pub struct Sidecar {
    /// `binaries/<name>-<triple>`: what tauri-build copies, a placeholder or a real sidecar.
    pub sidecar: PathBuf,
    /// `target/<profile>/<name>`: where tauri-build copies it, and where cargo puts the binary
    /// it builds under that name.
    pub beside: PathBuf,
    /// In [`STATE_DIR`]: the binary that was at `beside`, while tauri-build runs.
    pub kept: PathBuf,
    /// In [`STATE_DIR`]: the copy tauri-build left at `beside` (a hard link to it).
    pub copied: PathBuf,
}

impl Sidecar {
    /// The sidecar `name`, copied from `sidecar` into `beside_dir` ([`beside_the_binary`]).
    pub fn new(name: &str, sidecar: PathBuf, beside_dir: &Path) -> Sidecar {
        let state = beside_dir.join(STATE_DIR);
        Sidecar {
            sidecar,
            beside: beside_dir.join(name),
            kept: state.join(format!("{name}.kept")),
            copied: state.join(format!("{name}.copied")),
        }
    }

    /// Before tauri-build copies the sidecar to `beside`: keeps the binary that is there as
    /// `kept` (a hard link, so putting it back changes nothing about the file). Not kept: a
    /// placeholder, and tauri-build's own copy, which is the file the last build left
    /// (`copied`) or one equal to the sidecar (a build that was killed before it put anything
    /// back; the `kept` it left stays for this one).
    fn keep(&self) -> io::Result<()> {
        let beside = &self.beside;
        if !beside.is_file()
            || is_placeholder(beside)
            || same_bytes(beside, &self.copied)
            || same_bytes(beside, &self.sidecar)
        {
            return Ok(());
        }
        remove(&self.kept)?;
        link(beside, &self.kept)
    }

    /// After tauri-build: `kept` goes back to `beside`. With nothing kept, a placeholder there
    /// is removed, and a real sidecar's copy stays and is remembered as `copied`.
    fn put_back(&self) -> io::Result<()> {
        if self.kept.is_file() {
            fs::rename(&self.kept, &self.beside)?;
            // `rename` leaves both names when they are one file: tauri-build stopped before
            // its copy.
            remove(&self.kept)?;
            return remove(&self.copied);
        }
        remove(&self.copied)?;
        if is_placeholder(&self.beside) {
            return remove(&self.beside);
        }
        if self.beside.is_file() {
            link(&self.beside, &self.copied)?;
        }
        Ok(())
    }
}

/// Runs `build` (tauri-build) so that its copies of `sidecars` leave what the module's rules
/// say beside the app's binary: on its success, its error and its panic alike. The build's own
/// error comes first.
pub fn around<T, E: From<io::Error>>(
    sidecars: &[Sidecar],
    build: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    for s in sidecars {
        s.keep()?;
    }
    let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(build));
    let mut put_back = Ok(());
    for s in sidecars {
        // Each one, whatever happened to the others.
        let done = s.put_back();
        if put_back.is_ok() {
            put_back = done;
        }
    }
    let built = built.unwrap_or_else(|panic| std::panic::resume_unwind(panic))?;
    put_back?;
    Ok(built)
}

/// Whether `a` and `b` are files with the same contents.
fn same_bytes(a: &Path, b: &Path) -> bool {
    let len = |p: &Path| {
        fs::metadata(p)
            .ok()
            .filter(fs::Metadata::is_file)
            .map(|m| m.len())
    };
    match (len(a), len(b)) {
        (Some(x), Some(y)) if x == y => fs::read(a)
            .ok()
            .zip(fs::read(b).ok())
            .is_some_and(|(x, y)| x == y),
        _ => false,
    }
}

/// `to` becomes another name of `from` (a copy where the volume has no hard links).
fn link(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::hard_link(from, to).or_else(|_| fs::copy(from, to).map(|_| ()))
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `build.rs` writes for a missing sidecar.
    fn placeholder() -> String {
        format!("{MARKER} (app/src-tauri/build.rs)\necho 'placeholder x' >&2\nexit 127\n")
    }

    /// What tauri-build's `copy_binaries` does with an `externalBin`: removes the file beside
    /// the app's binary, then copies the sidecar there.
    fn tauri_build_copies(s: &Sidecar) {
        if s.beside.exists() {
            fs::remove_file(&s.beside).unwrap();
        }
        fs::copy(&s.sidecar, &s.beside).unwrap();
    }

    /// A build that copies the sidecar and succeeds.
    fn build(s: &Sidecar) {
        around(std::slice::from_ref(s), || {
            tauri_build_copies(s);
            Ok::<(), io::Error>(())
        })
        .unwrap();
    }

    /// A build that was killed after tauri-build's copy: nothing is put back.
    fn killed_build(s: &Sidecar) {
        s.keep().unwrap();
        tauri_build_copies(s);
    }

    /// What cargo does when it builds the binary: removes the file, then writes its own.
    fn cargo_builds(s: &Sidecar, binary: &[u8]) {
        if s.beside.exists() {
            fs::remove_file(&s.beside).unwrap();
        }
        fs::write(&s.beside, binary).unwrap();
    }

    struct Tree {
        _tmp: tempfile::TempDir,
        s: Sidecar,
    }

    /// `binaries/<name>-<triple>` holding `sidecar`, and an empty `target/debug` with the
    /// build script's `OUT_DIR` in it.
    fn tree(sidecar: &[u8]) -> Tree {
        let tmp = tempfile::tempdir().unwrap();
        let out_dir = tmp.path().join("target/debug/build/wintomac-app-0f/out");
        fs::create_dir_all(&out_dir).unwrap();
        fs::create_dir(tmp.path().join("binaries")).unwrap();
        let s = Sidecar::new(
            "wtm-dyld-exec",
            tmp.path()
                .join("binaries/wtm-dyld-exec-aarch64-apple-darwin"),
            beside_the_binary(&out_dir).unwrap(),
        );
        assert_eq!(s.beside, tmp.path().join("target/debug/wtm-dyld-exec"));
        assert_eq!(
            s.kept,
            tmp.path()
                .join("target/debug/.wintomac-app-sidecars/wtm-dyld-exec.kept")
        );
        fs::write(&s.sidecar, sidecar).unwrap();
        Tree { _tmp: tmp, s }
    }

    /// The two kinds of sidecar a debug build meets: `build.rs`'s placeholder (a tree with no
    /// real sidecars), and the release binary `build:sidecars` made (a tree that has built an
    /// .app).
    fn sidecars() -> [Vec<u8>; 2] {
        [placeholder().into_bytes(), b"a release wrapper".to_vec()]
    }

    const CARGOS: &[u8] = b"the wrapper cargo built";

    #[test]
    fn a_placeholder_is_told_from_a_binary() {
        let t = tree(placeholder().as_bytes());
        assert!(is_placeholder(&t.s.sidecar));
        fs::write(&t.s.beside, b"\xcf\xfa\xed\xfe a Mach-O file").unwrap();
        assert!(!is_placeholder(&t.s.beside));
        fs::write(&t.s.beside, "#!/bin/sh\n").unwrap();
        assert!(!is_placeholder(&t.s.beside), "shorter than the marker");
        assert!(!is_placeholder(&t.s.kept), "no file");
    }

    #[test]
    fn beside_the_binary_is_where_tauri_build_copies() {
        for (out_dir, beside) in [
            (
                "/r/target/debug/build/wintomac-app-0f/out",
                "/r/target/debug",
            ),
            (
                "/r/target/debug/build/wintomac-app/0f/out",
                "/r/target/debug",
            ),
            (
                "/r/target/aarch64-apple-darwin/release/build/wintomac-app-0f/out",
                "/r/target/aarch64-apple-darwin/release",
            ),
        ] {
            assert_eq!(
                beside_the_binary(Path::new(out_dir)),
                Some(Path::new(beside))
            );
        }
        assert_eq!(beside_the_binary(Path::new("/r/out")), None);
    }

    /// Cargo built the wrapper, then the app is compiled in debug (`cargo xtask check`,
    /// `cargo test -p wintomac-app`): neither a placeholder nor a real sidecar replaces
    /// cargo's binary, however often.
    #[test]
    fn the_binary_cargo_built_survives_every_copy() {
        for sidecar in sidecars() {
            let t = tree(&sidecar);
            cargo_builds(&t.s, CARGOS);
            for _ in 0..2 {
                build(&t.s);
                assert_eq!(fs::read(&t.s.beside).unwrap(), CARGOS);
                assert!(!t.s.kept.exists() && !t.s.copied.exists());
            }
            // A sidecar that changed in between (`build:sidecars` ran again) does not either.
            fs::write(&t.s.sidecar, b"a newer release wrapper").unwrap();
            build(&t.s);
            assert_eq!(fs::read(&t.s.beside).unwrap(), CARGOS);
        }
    }

    /// Cargo has not built the wrapper (or a build before this rule left a placeholder there):
    /// nothing is beside the app's binary afterwards, so the core reports a missing wrapper,
    /// not a broken one.
    #[test]
    fn with_no_binary_to_keep_a_placeholder_copy_is_removed() {
        for earlier_placeholder in [false, true] {
            let t = tree(placeholder().as_bytes());
            if earlier_placeholder {
                fs::write(&t.s.beside, placeholder()).unwrap();
            }
            build(&t.s);
            assert!(
                !t.s.beside.exists() && !t.s.kept.exists() && !t.s.copied.exists(),
                "earlier placeholder: {earlier_placeholder}"
            );
        }
    }

    /// A tree with real sidecars where cargo built nothing under that name: the sidecar's copy
    /// lands, and the next build replaces it with the sidecar of that time. Only a binary that
    /// is not tauri-build's own copy is kept.
    #[test]
    fn a_real_sidecar_lands_where_cargo_built_nothing_and_follows_binaries() {
        let t = tree(b"a release wrapper");
        for _ in 0..2 {
            build(&t.s);
            assert_eq!(fs::read(&t.s.beside).unwrap(), b"a release wrapper");
        }
        fs::write(&t.s.sidecar, b"a newer release wrapper").unwrap();
        build(&t.s);
        assert_eq!(fs::read(&t.s.beside).unwrap(), b"a newer release wrapper");
        assert!(!t.s.kept.exists());

        // Cargo builds the wrapper: from then on that one stays, against this sidecar and
        // the next.
        cargo_builds(&t.s, CARGOS);
        build(&t.s);
        assert_eq!(fs::read(&t.s.beside).unwrap(), CARGOS);
        fs::write(&t.s.sidecar, b"the newest release wrapper").unwrap();
        build(&t.s);
        assert_eq!(fs::read(&t.s.beside).unwrap(), CARGOS);

        // The sidecars go away (`binaries/` removed, `build.rs` writes a placeholder): the
        // earlier copy of a real one is tauri-build's to replace, and the placeholder goes.
        let t = tree(b"a release wrapper");
        build(&t.s);
        fs::write(&t.s.sidecar, placeholder()).unwrap();
        build(&t.s);
        assert!(!t.s.beside.exists() && !t.s.copied.exists());
    }

    /// tauri-build fails after it copied the sidecars (a resource it cannot read): the binary
    /// cargo built is back all the same, and the error is the build's.
    #[test]
    fn a_build_that_fails_after_the_copy_still_puts_the_binary_back() {
        for sidecar in sidecars() {
            let t = tree(&sidecar);
            cargo_builds(&t.s, CARGOS);
            let failed: Result<(), io::Error> = around(std::slice::from_ref(&t.s), || {
                tauri_build_copies(&t.s);
                Err(io::Error::other("resources: Permission denied"))
            });
            assert_eq!(
                failed.unwrap_err().to_string(),
                "resources: Permission denied"
            );
            assert_eq!(fs::read(&t.s.beside).unwrap(), CARGOS);
            assert!(!t.s.kept.exists());
        }
        // With nothing to keep, the placeholder copy of the failed build is removed as well.
        let t = tree(placeholder().as_bytes());
        let failed: Result<(), io::Error> = around(std::slice::from_ref(&t.s), || {
            tauri_build_copies(&t.s);
            Err(io::Error::other("failed"))
        });
        assert!(failed.is_err());
        assert!(!t.s.beside.exists());
    }

    /// tauri-build fails before it copies anything (a configuration it cannot read): what is
    /// beside the app's binary is as it was, and nothing is left kept.
    #[test]
    fn a_build_that_fails_before_the_copy_changes_nothing() {
        for sidecar in sidecars() {
            let t = tree(&sidecar);
            cargo_builds(&t.s, CARGOS);
            let failed: Result<(), io::Error> = around(std::slice::from_ref(&t.s), || {
                Err(io::Error::other("config"))
            });
            assert!(failed.is_err());
            assert_eq!(fs::read(&t.s.beside).unwrap(), CARGOS);
            assert!(!t.s.kept.exists() && !t.s.copied.exists());
        }
    }

    /// tauri-build panics after its copy (it unwraps in places): the same, and the panic goes
    /// on to the caller.
    #[test]
    fn a_build_that_panics_still_puts_the_binary_back() {
        for sidecar in sidecars() {
            let t = tree(&sidecar);
            cargo_builds(&t.s, CARGOS);
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                around(std::slice::from_ref(&t.s), || -> Result<(), io::Error> {
                    tauri_build_copies(&t.s);
                    panic!("tauri-build unwrapped an error (this test's own panic)");
                })
            }));
            assert!(panicked.is_err());
            assert_eq!(fs::read(&t.s.beside).unwrap(), CARGOS);
            assert!(!t.s.kept.exists());
        }
    }

    /// A build that was killed inside tauri-build left its copy beside the app's binary and
    /// the kept binary where it was kept: the next build puts that one back, unless cargo has
    /// put a newer one there since.
    #[test]
    fn a_kept_binary_of_a_build_that_was_killed_is_put_back_by_the_next() {
        for sidecar in sidecars() {
            let t = tree(&sidecar);
            cargo_builds(&t.s, CARGOS);
            killed_build(&t.s);
            assert_eq!(fs::read(&t.s.beside).unwrap(), sidecar, "the copy is live");
            build(&t.s);
            assert_eq!(fs::read(&t.s.beside).unwrap(), CARGOS);
            assert!(!t.s.kept.exists());

            // The same, but cargo built a newer wrapper in between: that one is kept.
            killed_build(&t.s);
            cargo_builds(&t.s, b"a newer wrapper cargo built");
            build(&t.s);
            assert_eq!(
                fs::read(&t.s.beside).unwrap(),
                b"a newer wrapper cargo built"
            );
            assert!(!t.s.kept.exists());
        }
    }

    /// Every sidecar is put back, also when one of them cannot be.
    #[test]
    fn each_sidecar_is_put_back_whatever_happens_to_the_others() {
        let (a, b) = (tree(placeholder().as_bytes()), tree(b"a release wrapper"));
        for t in [&a, &b] {
            cargo_builds(&t.s, CARGOS);
        }
        let both = [a.s, b.s];
        let failed: Result<(), io::Error> = around(&both, || {
            both.iter().for_each(tauri_build_copies);
            // Something else took the first one's place: its `kept` cannot go back there.
            fs::remove_file(&both[0].beside).unwrap();
            fs::create_dir(&both[0].beside).unwrap();
            Ok(())
        });
        assert!(failed.is_err());
        assert_eq!(fs::read(&both[1].beside).unwrap(), CARGOS);
    }
}
