//! Shared helpers for the xtask subcommands (not a subcommand itself). Owner: Core (WP-0.1).
//!
//! Every child process gets a Rust deadline (ARCHITECTURE §19: no `perl alarm` wrappers).

use anyhow::{Context, Result, bail};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Exit code of a subcommand that is not implemented yet (MILESTONES "Ownership rules").
pub const EXIT_NOT_IMPLEMENTED: u8 = 3;

/// How long a terminated child gets between SIGTERM and SIGKILL.
const TERM_GRACE: Duration = Duration::from_secs(10);

/// The workspace root (xtask/ sits directly below it).
pub fn repo_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| manifest.to_path_buf())
}

/// `cargo` (the one that runs us, so the pinned toolchain), started in the workspace root.
pub fn cargo() -> Command {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut c = Command::new(cargo);
    c.current_dir(repo_root());
    c
}

/// Prints the standard message for a stub and returns exit code 3.
pub fn not_implemented(cmd: &str, owner: &str, ignored: &[String]) -> ExitCode {
    eprintln!(
        "cargo xtask {cmd}: not implemented yet (owner: {owner}; see docs/MILESTONES.md). Exit 3."
    );
    if !ignored.is_empty() {
        eprintln!("cargo xtask {cmd}: ignored arguments: {ignored:?}");
    }
    ExitCode::from(EXIT_NOT_IMPLEMENTED)
}

/// The result of one `cargo xtask check` step (or of a hook a step calls).
#[derive(Debug, PartialEq, Eq)]
pub enum StepOutcome {
    Ok,
    Skipped(String),
    Failed(Vec<String>),
}

/// What a domain hook (catalog, recipes) reports to `cargo xtask check`.
#[derive(Debug, PartialEq, Eq)]
pub enum Hook {
    /// The hook ran and found nothing wrong.
    #[allow(dead_code)] // returned by the owners' hooks once they are implemented
    Done,
    /// The owning WP has not implemented the hook yet.
    NotYet(&'static str),
}

/// Output of [`run_capture`].
#[derive(Debug)]
pub struct Captured {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `cmd` with inherited stdio, terminating it after `deadline`.
pub fn run_inherit(cmd: &mut Command, deadline: Duration) -> Result<ExitStatus> {
    let what = describe(cmd);
    let mut child = cmd
        .stdin(Stdio::null())
        .spawn()
        .with_context(|| format!("spawn {what}"))?;
    wait_with_deadline(&mut child, deadline, &what)
}

/// Runs `cmd` capturing stdout and stderr (drained on threads so the pipes never block),
/// terminating it after `deadline`.
pub fn run_capture(cmd: &mut Command, deadline: Duration) -> Result<Captured> {
    let what = describe(cmd);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn {what}"))?;
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let status = wait_with_deadline(&mut child, deadline, &what)?;
    Ok(Captured {
        status,
        stdout: join_drain(out),
        stderr: join_drain(err),
    })
}

fn drain<R: Read + Send + 'static>(r: Option<R>) -> Option<JoinHandle<String>> {
    r.map(|mut r| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    })
}

fn join_drain(h: Option<JoinHandle<String>>) -> String {
    h.and_then(|h| h.join().ok()).unwrap_or_default()
}

fn wait_with_deadline(child: &mut Child, deadline: Duration, what: &str) -> Result<ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().with_context(|| format!("wait {what}"))? {
            return Ok(status);
        }
        if start.elapsed() > deadline {
            terminate(child);
            bail!(
                "{what} exceeded its deadline of {} s and was killed",
                deadline.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// SIGTERM, then SIGKILL after a grace period; always reaps the child.
pub fn terminate(child: &mut Child) {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    if let Ok(pid) = i32::try_from(child.id()) {
        let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);
    }
    let start = Instant::now();
    while start.elapsed() < TERM_GRACE {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// `prog arg arg …` for messages.
pub fn describe(cmd: &Command) -> String {
    let mut s = cmd.get_program().to_string_lossy().into_owned();
    for a in cmd.get_args() {
        s.push(' ');
        s.push_str(&a.to_string_lossy());
    }
    s
}

/// Every `*.toml` file under `dir`, sorted, skipping `target/` and hidden directories.
pub fn toml_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    walk(dir, &mut |p| {
        if p.extension().is_some_and(|e| e == "toml") {
            out.push(p.to_path_buf());
        }
    })?;
    out.sort();
    Ok(out)
}

/// Every `*.rs` file under `dir`, sorted, skipping `target/` and hidden directories.
pub fn rust_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    walk(dir, &mut |p| {
        if p.extension().is_some_and(|e| e == "rs") {
            out.push(p.to_path_buf());
        }
    })?;
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, f: &mut dyn FnMut(&Path)) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("read_dir {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let ty = entry.file_type()?;
        if ty.is_dir() {
            if name == "target" || name == "node_modules" || name.starts_with('.') {
                continue;
            }
            walk(&path, f)?;
        } else if ty.is_file() {
            f(&path);
        }
    }
    Ok(())
}
