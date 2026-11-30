//! Rosetta 2: the hardened probe behind `doctor`'s `rosetta` check, the spawn classifier for a
//! missing Rosetta, and the FAQ text for macOS's "Support Ending for Intel-based Apps" notice
//! (research 09 §5; the user's decision U8 of 2026-11-09; WP-4.4).
//!
//! **Facts** (research 09 §5, corrected 2026-11-09): macOS 27.2 keeps an existing Rosetta;
//! upgrades to macOS 27.0 and 27.1 removed it (release note 163213094), and a new Mac has none
//! until something installs it. Apple calls macOS 27 the last release with full Rosetta and keeps
//! it after that only for older, unmaintained games. Every Wine loader wintomac runs is x86_64, so
//! without Rosetta nothing starts: `posix_spawn` fails with `EBADARCH` ("Bad CPU type in
//! executable", [`EBADARCH`]).
//!
//! **The probe** ([`probe_this_mac`], [`decide`]) never trusts one signal alone:
//! 1. an x86_64 program actually runs: the first candidate whose file *has* an x86_64 slice
//!    ([`has_x86_64_slice`], read from its Mach-O header) runs under `arch -x86_64`. A
//!    wintomac-owned x86_64 helper comes first when the build ships one (none does yet: a
//!    request to Core), then system binaries that carry an x86_64 slice today (`/usr/bin/true`
//!    and others). A run is the definitive yes; "Bad CPU type" on a file that has the slice is
//!    the definitive no.
//! 2. Rosetta's runtime file (`/Library/Apple/usr/libexec/oah/libRosettaRuntime`, what
//!    `wtm_sys::procinfo::rosetta_installed` reads) decides only when no candidate with an
//!    x86_64 slice exists (system binaries may lose theirs in a later macOS: research 09 §5's
//!    false negative of the old `arch -x86_64 /usr/bin/true` probe).
//! 3. Anything else is `Unknown` (a `warn`, never a `fail`).
//!
//! **Installing Rosetta is the user's action** (ARCHITECTURE §16.2, §17; CCR-1.9-2): nothing
//! here installs it or agrees to Apple's licence. `doctor` reports a missing Rosetta and says how
//! to install it ([`check_message`]); the app's Install Rosetta flow (a wintomac x86_64 helper
//! started so that macOS shows its own Rosetta dialog and licence) is an open contract change
//! (contract-changes "M4: WP-4.4" R1, R2).

use std::path::{Path, PathBuf};
use std::time::Duration;

/// `errno` of `posix_spawn`/`execve` for an executable of no runnable architecture: an x86_64
/// program without Rosetta ("Bad CPU type in executable").
pub const EBADARCH: i32 = 86;

/// Whether a spawn error is [`EBADARCH`]: the typed `RosettaMissing` a launch maps it to.
pub fn is_bad_cpu_type(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(EBADARCH)
}

/// Rosetta's runtime file (as `wtm_sys::procinfo::rosetta_installed` reads it).
pub const RUNTIME_FILE: &str = "/Library/Apple/usr/libexec/oah/libRosettaRuntime";

/// System programs that carry an x86_64 slice on macOS 26 (measured with `lipo -archs` on
/// 26.6.2: `x86_64 arm64e` each). The probe tries them in order, each only if its file still has
/// the slice.
pub const SYSTEM_CANDIDATES: [&str; 4] =
    ["/usr/bin/true", "/usr/bin/false", "/bin/echo", "/bin/ls"];

/// The name of the wintomac-owned x86_64 probe, beside the running binary, once a build ships one
/// (contract-changes "M4: WP-4.4" request R1). It must exit 0 and do nothing else.
pub const OWN_HELPER: &str = "wtm-x86-probe";

/// The Rosetta helper the app bundle carries (WP-4.5.2, G5): an x86_64-only app in
/// `jmac.app/Contents/Helpers` whose program exits 0 at once. The app opens it through
/// LaunchServices (`wtm_sys::lsregister::open_app`) so that macOS offers its own Rosetta install.
/// The probe runs its program only as its last candidate, once no system program has an x86_64
/// slice left: macOS 26 may name a bundle whose x86_64 program runs in its "Support Ending for
/// Intel-based Apps" notice, and a doctor run must not make it name jmac. Built and signed by
/// `app/scripts/build-rosetta-helper.mjs`.
pub const HELPER_APP: &str = "jmac-rosetta.app";
/// The helper's program, in its `Contents/MacOS`.
pub const HELPER_EXE: &str = "jmac-rosetta";

/// The helper bundle of the app whose `Contents/MacOS` holds `exe` (symlinks resolved first, so
/// the CLI started through `$DATA/bin/jmac` finds it too); `None` outside an app bundle
/// (a dev build, tests). Only the path: the caller checks that it exists.
pub fn helper_app(exe: &Path) -> Option<PathBuf> {
    let exe = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    let app = wtm_sys::translocation::bundle_of(&exe)?;
    Some(app.join("Contents/Helpers").join(HELPER_APP))
}

/// The helper's program inside [`helper_app`].
pub fn helper_exe(app: &Path) -> PathBuf {
    app.join("Contents/MacOS").join(HELPER_EXE)
}

/// How long the exec probe may take (Rosetta translates the program on its first run).
pub const EXEC_DEADLINE: Duration = Duration::from_secs(30);

/// What Rosetta's state is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Installed,
    Missing,
    /// An Intel Mac: x86_64 runs natively.
    NotNeeded,
    /// The signals disagree or could not be read.
    Unknown,
}

impl State {
    pub fn key(self) -> &'static str {
        match self {
            State::Installed => "installed",
            State::Missing => "missing",
            State::NotNeeded => "not-needed",
            State::Unknown => "unknown",
        }
    }
}

/// The result of the exec probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exec {
    /// The candidate's x86_64 slice ran (exit 0).
    Ran(PathBuf),
    /// `posix_spawn` refused it: "Bad CPU type in executable" (the file has an x86_64 slice).
    BadCpuType(PathBuf),
    /// No candidate has an x86_64 slice.
    NoCandidate,
    /// It ran but failed otherwise, or the probe could not run.
    Failed(PathBuf, String),
}

/// What the probe saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    /// An Apple Silicon Mac (this process is arm64, or x86_64 translated by Rosetta).
    pub apple_silicon: bool,
    /// This process itself runs translated (then Rosetta is there by definition).
    pub translated: bool,
    /// [`RUNTIME_FILE`] exists.
    pub runtime_file: bool,
    pub exec: Exec,
}

/// The probe's answer, with the reason in words (for `doctor`'s message).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub state: State,
    pub detail: String,
}

/// The decision table of the module docs.
pub fn decide(e: &Evidence) -> Verdict {
    let v = |state, detail: String| Verdict { state, detail };
    if !e.apple_silicon {
        return v(State::NotNeeded, "an Intel Mac runs x86_64 natively".into());
    }
    if e.translated {
        return v(State::Installed, "jmac itself runs under Rosetta".into());
    }
    match &e.exec {
        Exec::Ran(p) => v(
            State::Installed,
            format!("an x86_64 program ran ({})", p.display()),
        ),
        Exec::BadCpuType(p) => v(
            State::Missing,
            format!(
                "an x86_64 program could not start ({}: Bad CPU type in executable){}",
                p.display(),
                if e.runtime_file {
                    "; Rosetta's runtime file is there, so its install is broken"
                } else {
                    ""
                }
            ),
        ),
        Exec::NoCandidate if e.runtime_file => v(
            State::Installed,
            format!("Rosetta's runtime file is there ({RUNTIME_FILE}); no x86_64 program to run"),
        ),
        Exec::NoCandidate => v(
            State::Missing,
            format!("no Rosetta runtime ({RUNTIME_FILE}) and no x86_64 program to try"),
        ),
        Exec::Failed(p, why) if e.runtime_file => v(
            State::Installed,
            format!(
                "Rosetta's runtime file is there; the x86_64 probe ({}) failed otherwise: {why}",
                p.display()
            ),
        ),
        Exec::Failed(p, why) => v(
            State::Unknown,
            format!(
                "no Rosetta runtime file, and the x86_64 probe ({}) failed without saying \
                 why: {why}",
                p.display()
            ),
        ),
    }
}

const CPU_TYPE_X86_64: u32 = 0x0100_0007;

/// Whether a Mach-O file (thin or fat, 32- or 64-bit headers) carries an x86_64 slice, from its
/// first bytes (a fat header lists at most a few slices; 4 KiB is plenty).
pub fn has_x86_64_slice(head: &[u8]) -> bool {
    let be = |o: usize| {
        head.get(o..o + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let le = |o: usize| {
        head.get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    match be(0) {
        // Thin, little-endian: MH_MAGIC_64 / MH_MAGIC as bytes CF FA ED FE / CE FA ED FE.
        Some(0xCFFA_EDFE | 0xCEFA_EDFE) => le(4) == Some(CPU_TYPE_X86_64),
        // Fat: FAT_MAGIC (20-byte fat_arch) or FAT_MAGIC_64 (32-byte fat_arch_64), big-endian.
        Some(m @ (0xCAFE_BABE | 0xCAFE_BABF)) => {
            let step = if m == 0xCAFE_BABE { 20 } else { 32 };
            let n = be(4).unwrap_or(0).min(32) as usize;
            (0..n).any(|i| be(8 + i * step) == Some(CPU_TYPE_X86_64))
        }
        _ => false,
    }
}

/// [`has_x86_64_slice`] of the file at `p` (an unreadable file has none).
pub fn file_has_x86_64_slice(p: &Path) -> bool {
    use std::io::Read as _;
    let mut head = vec![0u8; 4096];
    let Ok(mut f) = std::fs::File::open(p) else {
        return false;
    };
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    head.truncate(n);
    has_x86_64_slice(&head)
}

/// The exec probe's candidates in order: the wintomac-owned probe beside `exe_dir` (when the
/// build ships one), [`SYSTEM_CANDIDATES`], then the bundle's Rosetta helper ([`HELPER_APP`],
/// when `exe_dir` is an app's `Contents/MacOS`; last, see there); only files that have an x86_64
/// slice.
pub fn candidates(exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let bundled = exe_dir
        .and_then(|d| helper_app(&d.join(HELPER_EXE)))
        .map(|app| helper_exe(&app));
    exe_dir
        .map(|d| d.join(OWN_HELPER))
        .into_iter()
        .chain(SYSTEM_CANDIDATES.iter().map(PathBuf::from))
        .chain(bundled)
        .filter(|p| file_has_x86_64_slice(p))
        .collect()
}

/// Classifies one `arch -x86_64 <candidate>` run from its exit code and stderr.
pub fn classify_exec(candidate: &Path, code: i32, stderr: &str) -> Exec {
    if code == 0 {
        Exec::Ran(candidate.to_path_buf())
    } else if stderr.contains("Bad CPU type") {
        Exec::BadCpuType(candidate.to_path_buf())
    } else {
        let why = stderr
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("no message")
            .trim()
            .to_owned();
        Exec::Failed(candidate.to_path_buf(), format!("exit {code}: {why}"))
    }
}

/// Probes this Mac (bounded: one `arch -x86_64` run of the first candidate).
pub fn probe_this_mac() -> Evidence {
    let translated = wtm_sys::procinfo::is_translated();
    let apple_silicon = cfg!(target_arch = "aarch64") || translated;
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    let exec = if !apple_silicon || translated {
        Exec::NoCandidate
    } else {
        match candidates(exe_dir.as_deref()).into_iter().next() {
            None => Exec::NoCandidate,
            Some(c) => {
                let arg = c.display().to_string();
                match crate::probe::run_capture("/usr/bin/arch", &["-x86_64", &arg], EXEC_DEADLINE)
                {
                    Ok((_, err, code)) => classify_exec(&c, code, &err),
                    Err(e) => Exec::Failed(c, e),
                }
            }
        }
    };
    Evidence {
        apple_silicon,
        translated,
        runtime_file: Path::new(RUNTIME_FILE).exists(),
        exec,
    }
}

/// The doctor check's message for a verdict.
pub fn check_message(v: &Verdict) -> String {
    match v.state {
        State::Installed => format!("Rosetta 2 is installed: {}", v.detail),
        State::NotNeeded => format!("Rosetta 2 is not needed: {}", v.detail),
        State::Missing => format!(
            "Rosetta 2 is missing ({}). Windows games need it. A new Mac has none, and \
             upgrades to macOS 27.0 or 27.1 removed it (macOS 27.2 keeps it). Install it with \
             Install Rosetta in jmac, which opens macOS's own installer, and accept Apple's \
             licence there; then check again.",
            v.detail
        ),
        State::Unknown => format!(
            "could not tell whether Rosetta 2 is installed: {}",
            v.detail
        ),
    }
}

/// The CLI's way to install a missing Rosetta (`doctor`'s hint, printed after the message): macOS's
/// own command, which asks for Apple's licence itself. wintomac never runs it, and nothing here
/// agrees to the licence. `None` unless Rosetta is missing.
pub fn check_hint(v: &Verdict) -> Option<&'static str> {
    (v.state == State::Missing).then_some(
        "or run `softwareupdate --install-rosetta` in Terminal and accept Apple's licence there",
    )
}

/// The FAQ entry's title (help, `/welcome`, `/diagnostics`, `doctor`).
pub const FAQ_TITLE: &str = "macOS says \"Support Ending for Intel-based Apps\"";

/// The FAQ entry (research 09 §5's draft, with its corrected Rosetta facts). It promises nothing
/// about Apple's games exception, never advises turning off notifications or SIP, and does not
/// hide the notice.
pub const FAQ_TEXT: &str = "macOS may say \"Support Ending for Intel-based Apps\" about a \
jmac launcher such as steam-client-67e29fb3. These are jmac's hidden per-game launchers. \
Windows games currently run through Apple's Rosetta translator, so macOS flags them. Nothing is \
broken and you don't need to do anything: games keep working on macOS 26 and 27. Apple says that \
after macOS 27, Rosetta continues only for certain older games, and has not said whether that \
covers Windows games. jmac is preparing a version that doesn't need Rosetta and will move \
your games and saves over when it's ready. If a launcher is moved to the Trash, jmac rebuilds \
it the next time you play. If Rosetta isn't installed (a new Mac, or an upgrade to macOS 27.0 or \
27.1; macOS 27.2 keeps it), jmac tells you, and you install it yourself: macOS asks you to \
accept Apple's licence first.";

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(exec: Exec, runtime_file: bool) -> Evidence {
        Evidence {
            apple_silicon: true,
            translated: false,
            runtime_file,
            exec,
        }
    }

    #[test]
    fn rosetta_decision_trusts_a_real_run_over_the_runtime_file() {
        let t = PathBuf::from("/usr/bin/true");
        assert_eq!(
            decide(&ev(Exec::Ran(t.clone()), false)).state,
            State::Installed
        );
        assert_eq!(
            decide(&ev(Exec::Ran(t.clone()), true)).state,
            State::Installed
        );
        // A file with the slice that cannot start: missing, even with the runtime file there.
        assert_eq!(
            decide(&ev(Exec::BadCpuType(t.clone()), false)).state,
            State::Missing
        );
        let broken = decide(&ev(Exec::BadCpuType(t.clone()), true));
        assert_eq!(broken.state, State::Missing);
        assert!(broken.detail.contains("broken"), "{broken:?}");
        // No candidate with an x86_64 slice (a future macOS): the runtime file decides.
        assert_eq!(decide(&ev(Exec::NoCandidate, true)).state, State::Installed);
        assert_eq!(decide(&ev(Exec::NoCandidate, false)).state, State::Missing);
        // Some other failure: never a `Missing` on that alone.
        let f = Exec::Failed(t.clone(), "exit 1: killed".into());
        assert_eq!(decide(&ev(f.clone(), true)).state, State::Installed);
        assert_eq!(decide(&ev(f, false)).state, State::Unknown);
        // Intel Macs and translated processes.
        let mut intel = ev(Exec::NoCandidate, false);
        intel.apple_silicon = false;
        assert_eq!(decide(&intel).state, State::NotNeeded);
        let mut tr = ev(Exec::NoCandidate, false);
        tr.translated = true;
        assert_eq!(decide(&tr).state, State::Installed);
    }

    #[test]
    fn rosetta_exec_probe_reads_bad_cpu_type_from_arch() {
        let t = Path::new("/usr/bin/true");
        assert_eq!(classify_exec(t, 0, ""), Exec::Ran(t.into()));
        assert_eq!(
            classify_exec(
                t,
                1,
                "arch: posix_spawnp: /usr/bin/true: Bad CPU type in executable\n"
            ),
            Exec::BadCpuType(t.into())
        );
        assert!(
            matches!(classify_exec(t, 137, "Killed: 9\n"), Exec::Failed(_, w) if w.contains("Killed"))
        );
        assert!(is_bad_cpu_type(&std::io::Error::from_raw_os_error(
            EBADARCH
        )));
        assert!(!is_bad_cpu_type(&std::io::Error::from_raw_os_error(2)));
    }

    #[test]
    fn rosetta_slices_are_read_from_mach_o_headers() {
        // Thin x86_64 and thin arm64 (MH_MAGIC_64, little-endian cputype).
        let thin = |cpu: u32| {
            let mut b = vec![0xCF, 0xFA, 0xED, 0xFE];
            b.extend_from_slice(&cpu.to_le_bytes());
            b
        };
        assert!(has_x86_64_slice(&thin(CPU_TYPE_X86_64)));
        assert!(!has_x86_64_slice(&thin(0x0100_000C)));
        // Fat with arm64e only, then x86_64 + arm64e (big-endian fat_arch, 20 bytes each).
        let fat = |cpus: &[u32]| {
            let mut b = vec![0xCA, 0xFE, 0xBA, 0xBE];
            b.extend_from_slice(&u32::try_from(cpus.len()).unwrap().to_be_bytes());
            for c in cpus {
                b.extend_from_slice(&c.to_be_bytes());
                b.extend_from_slice(&[0u8; 16]);
            }
            b
        };
        assert!(!has_x86_64_slice(&fat(&[0x0100_000C])));
        assert!(has_x86_64_slice(&fat(&[CPU_TYPE_X86_64, 0x0100_000C])));
        assert!(has_x86_64_slice(&fat(&[0x0100_000C, CPU_TYPE_X86_64])));
        // Not a Mach-O (a shell script, a PE file), or truncated.
        assert!(!has_x86_64_slice(b"#!/bin/sh\n"));
        assert!(!has_x86_64_slice(b"MZ\x90\x00"));
        assert!(!has_x86_64_slice(&[0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 1]));
    }

    #[test]
    fn rosetta_candidates_put_an_x86_64_helper_first_and_skip_one_without_the_slice() {
        let system: Vec<PathBuf> = SYSTEM_CANDIDATES.iter().map(PathBuf::from).collect();
        // A helper beside the binary that is not x86_64 (a script) is skipped.
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(OWN_HELPER), b"#!/bin/sh\nexit 0\n").unwrap();
        let c = candidates(Some(d.path()));
        assert!(!c.contains(&d.path().join(OWN_HELPER)), "{c:?}");
        assert!(c.iter().all(|p| system.contains(p)), "{c:?}");
        // A thin x86_64 Mach-O helper comes first, before any system binary.
        let mut thin = vec![0xCF, 0xFA, 0xED, 0xFE];
        thin.extend_from_slice(&CPU_TYPE_X86_64.to_le_bytes());
        thin.resize(64, 0);
        std::fs::write(d.path().join(OWN_HELPER), &thin).unwrap();
        let c = candidates(Some(d.path()));
        assert_eq!(c.first(), Some(&d.path().join(OWN_HELPER)), "{c:?}");
        assert!(c[1..].iter().all(|p| system.contains(p)), "{c:?}");
        // Without a helper directory only the system binaries that have the slice remain, in order.
        let c = candidates(None);
        let want: Vec<PathBuf> = system
            .into_iter()
            .filter(|p| file_has_x86_64_slice(p))
            .collect();
        assert_eq!(c, want);
    }

    /// WP-4.5.2: in an app bundle, the Rosetta helper's program comes last, after the system
    /// programs (so a doctor run on a Mac whose system programs still have the slice never runs
    /// it); outside one (a dev build) there is no helper path.
    #[test]
    fn rosetta_candidates_end_with_the_bundles_helper() {
        let d = tempfile::tempdir().unwrap();
        let macos = d.path().join("jmac.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let app = helper_app(&macos.join("wintomac-app")).unwrap();
        assert!(
            app.ends_with("jmac.app/Contents/Helpers/jmac-rosetta.app"),
            "{app:?}"
        );
        let exe = helper_exe(&app);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let mut thin = vec![0xCF, 0xFA, 0xED, 0xFE];
        thin.extend_from_slice(&CPU_TYPE_X86_64.to_le_bytes());
        thin.resize(64, 0);
        std::fs::write(&exe, &thin).unwrap();
        let c = candidates(Some(&macos));
        assert_eq!(c.last(), Some(&exe), "{c:?}");
        let system: Vec<PathBuf> = SYSTEM_CANDIDATES
            .iter()
            .map(PathBuf::from)
            .filter(|p| file_has_x86_64_slice(p))
            .collect();
        assert_eq!(c[..c.len() - 1], system[..], "{c:?}");
        assert_eq!(helper_app(&d.path().join("target/debug/wintomac")), None);
        assert_eq!(helper_app(Path::new("/")), None);
    }

    #[test]
    fn rosetta_faq_and_messages_carry_the_corrected_facts() {
        for t in [
            FAQ_TEXT.to_owned(),
            check_message(&Verdict {
                state: State::Missing,
                detail: "x".into(),
            }),
        ] {
            assert!(t.contains("27.0 or 27.1"), "{t}");
            assert!(t.contains("27.2 keeps it"), "{t}");
            assert!(!t.to_lowercase().contains("every macos 27 upgrade"), "{t}");
        }
        let missing = check_message(&Verdict {
            state: State::Missing,
            detail: "x".into(),
        });
        // What the user can do, themselves: macOS's own installer through the app's button (the
        // message the app shows names no command), or macOS's own command in the CLI's hint;
        // nothing agrees to Apple's licence for them.
        assert!(missing.contains("Install Rosetta"), "{missing}");
        assert!(!missing.contains('`'), "{missing}");
        let v = Verdict {
            state: State::Missing,
            detail: "x".into(),
        };
        let hint = check_hint(&v).unwrap();
        assert!(
            hint.contains("run `softwareupdate --install-rosetta`"),
            "{hint}"
        );
        assert!(!hint.contains("--agree-to-license"), "{hint}");
        for state in [State::Installed, State::NotNeeded, State::Unknown] {
            let v = Verdict {
                state,
                detail: "x".into(),
            };
            assert_eq!(check_hint(&v), None, "{state:?}");
        }
        for t in [missing.as_str(), FAQ_TEXT] {
            assert!(!t.contains("--agree-to-license"), "{t}");
            assert!(!t.contains("jmac asks for your agreement"), "{t}");
        }
        // The draft's promises: none about Apple's games exception, no advice to hide it.
        assert!(FAQ_TEXT.contains("has not said whether that covers Windows games"));
        for banned in ["SIP", "turn off notifications", "disable"] {
            assert!(!FAQ_TEXT.contains(banned), "{banned}");
        }
    }
}
