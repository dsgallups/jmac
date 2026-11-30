//! wintomac-cli: the `jmac` command line (ARCHITECTURE §16.5; `wintomac` before WP-4.5.10, and
//! still the dev cargo binary's name). Every feature lands here first, and MILESTONES'
//! acceptance checks drive the product through it.
//!
//! Owner: Core (WP-0.3): `lib.rs`, `main.rs`, `cli.rs` (the clap tree), `output.rs` (the output
//! contract) and `cmd/mod.rs`. Each `cmd/<domain>.rs` belongs to one work package (named at the
//! top of the file). The output keys are frozen in `docs/design/interfaces/cli.md`.
//!
//! The library is the whole CLI. [`entry`] is the program: it picks `Core` or `FakeCore`
//! (`WINTOMAC_FAKE_CORE=1`), installs the crash hook and prints; `main.rs` and the app's multi-call
//! binary call it. Tests run [`run_args`] against `FakeCore` (output snapshots) and `Core` (every
//! M0 stub exits 3).
#![forbid(unsafe_code)]

pub mod cli;
pub(crate) mod cmd;
pub mod logging;
pub mod output;

use clap::Parser;
use std::ffi::OsString;
use std::io::Write as _;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use wintomac_core::model::{CoreError, CoreEvent, JobEvent, NoticeCode};
use wintomac_core::{Core, CoreApi, CoreConfig, DataRoot, FakeCore, crash};

use cli::Command;

pub use cli::Cli;
pub use output::Report;

/// Exit codes (§16.5).
pub mod exit {
    pub const OK: u8 = 0;
    pub const FAILURE: u8 = 1;
    pub const USAGE: u8 = 2;
    pub const NOT_IMPLEMENTED: u8 = 3;
    pub const NEEDS_USER: u8 = 4;
}

/// What a run printed and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: u8,
    /// The structured stdout (empty for `--help` and usage errors), for tests.
    pub report: Report,
}

/// Options that differ between the binary and tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunOptions {
    /// Print job progress to stderr while waiting.
    pub progress: bool,
}

/// The names under which the app's multi-call binary is the CLI (§16.4): `jmac`, the Terminal
/// command since the rename (WP-4.5.10: `$DATA/bin/jmac` and `~/.local/bin/jmac` are links to
/// the binary), and the names from before it, `wintomac` (the dev cargo binary) and
/// `wintomac-cli`. The app bundle's main executable (`wintomac-app`, [`APP_EXE`]) is none of
/// them, so a double-click never starts the CLI.
pub const CLI_NAMES: [&str; 3] = ["jmac", "wintomac", "wintomac-cli"];

/// The app bundle's main executable (`CFBundleExecutable`; the `wintomac-app` package's binary,
/// which Tauri does not rename): never one of [`CLI_NAMES`].
pub const APP_EXE: &str = "wintomac-app";

/// What a shipped app's binary is asked to be (multi-call, §16.4): the CLI when it runs under
/// one of [`CLI_NAMES`] (`$DATA/bin/jmac` is a link to it) or with `--cli` first, with the
/// arguments the CLI should parse; `None` for the app itself.
pub fn cli_args<I>(argv: I) -> Option<Vec<OsString>>
where
    I: IntoIterator<Item = OsString>,
{
    let mut argv: Vec<OsString> = argv.into_iter().collect();
    let name = std::path::Path::new(argv.first()?).file_name()?;
    if CLI_NAMES.iter().any(|n| name == *n) {
        return Some(argv);
    }
    if argv.get(1).is_some_and(|a| a == "--cli") {
        argv.remove(1);
        return Some(argv);
    }
    None
}

/// The real binary of `exe` when `exe` is a link to it (`$DATA/bin/jmac`, or
/// `~/.local/bin/jmac` → that; ARCHITECTURE §24, WP-4.5.2 G11); `None` when `exe` is not a
/// link. On macOS `current_exe` names the link itself, while the core looks beside the running
/// binary for what the app bundle carries (`wtm-dyld-exec`, the canary programs, the Rosetta
/// helper), so a CLI started through a link runs again as its real binary first.
pub fn through_link(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let linked = std::fs::symlink_metadata(exe).is_ok_and(|m| m.file_type().is_symlink());
    if !linked {
        return None;
    }
    std::fs::canonicalize(exe).ok().filter(|real| real != exe)
}

/// Runs this process again as its real binary when it was started through a link
/// ([`through_link`]), with the same arguments (`argv[0]` kept, so it is still the CLI) and
/// environment. Returns only when there was no link, or when that `exec` failed (then the CLI
/// runs here, as before).
fn reexec_through_link() {
    use std::os::unix::process::CommandExt as _;
    let Some(real) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(through_link)
    else {
        return;
    };
    let mut argv = std::env::args_os();
    let mut cmd = std::process::Command::new(&real);
    if let Some(arg0) = argv.next() {
        cmd.arg0(arg0);
    }
    let e = cmd.args(argv).exec();
    eprintln!("jmac: could not run {}: {e}", real.display());
}

/// The whole program, for `main`:
/// - `WINTOMAC_FAKE_CORE=1` runs on `FakeCore` (scripted data, nothing touches disk or Wine);
/// - the panic hook writes `crash/<ts>.log` under the log directory of the data root (§7.6);
/// - `tracing` goes to stderr ([`logging`], `WINTOMAC_LOG`, Settings' `verbose_logs`);
/// - the product core runs its start-up recovery (`Core::start`: the store's startup cleanup,
///   re-adoption of journaled sessions whose owner died, §7.6) before the command, except a leak
///   check, which runs neither `Core::start` nor the progress listener (whose `listen` would run
///   the same start-up and adopt the job journal), so it leaves the root as it was (Finding 32);
/// - debug builds only: `WINTOMAC_DEBUG_PANIC=1` panics on purpose, so the hook can be tested.
pub fn entry<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    reexec_through_link();
    let root = DataRoot::from_env();
    if let Ok(r) = &root {
        crash::install("wintomac-cli", r.crash_dir());
    }
    let cli = match parse(args) {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            return ExitCode::from(clap_exit_code(&e));
        }
    };
    #[cfg(debug_assertions)]
    if std::env::var_os("WINTOMAC_DEBUG_PANIC").is_some_and(|v| v == "1") {
        panic!("WINTOMAC_DEBUG_PANIC=1: deliberate panic to test the crash hook");
    }
    logging::init(root.as_ref().is_ok_and(wintomac_core::verbose_logs));
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("jmac: cannot start the async runtime: {e}");
            return ExitCode::from(exit::FAILURE);
        }
    };
    let fake = std::env::var_os("WINTOMAC_FAKE_CORE").is_some_and(|v| v == "1");
    let may_start_client = may_start_client(&cli.command);
    let untouched = leaves_root_untouched(&cli.command);
    let mut product = None;
    let core: Arc<dyn CoreApi> = if fake {
        // Short steps: scripted jobs finish in well under a second.
        Arc::new(FakeCore::with_step(Duration::from_millis(5)))
    } else {
        match root {
            Ok(root) => {
                let core = Arc::new(Core::new(CoreConfig::product(root)));
                if !untouched {
                    runtime.block_on(core.start());
                }
                product = Some(core.clone());
                core
            }
            Err(e) => {
                println!("error={}", wintomac_core::cli_error_key(&e));
                println!("message={}", e.message);
                eprintln!("jmac: {}", e.message);
                return ExitCode::from(exit::FAILURE);
            }
        }
    };
    // A client this `run` started has nothing to stop it after this process (§12.2 step 12). One
    // that was up already is someone else's: the user's, or the app's to idle out.
    let started = match &product {
        Some(core) if may_start_client => !runtime.block_on(core.steam_client_running()),
        _ => false,
    };
    let out = runtime.block_on(execute(
        cli,
        core,
        RunOptions {
            progress: !untouched,
        },
    ));
    print!("{}", out.stdout);
    eprint!("{}", out.stderr);
    if let Some(core) = product.filter(|_| started) {
        let _ = std::io::stdout().flush();
        runtime.block_on(core.stop_idle_steam_client());
    }
    ExitCode::from(out.code)
}

/// Whether this command can start the Windows Steam client: `run` of a Steam title goes through
/// the Steam gate, and no idle stop watches the client after this process.
fn may_start_client(c: &Command) -> bool {
    matches!(c, Command::Run(a) if a.game.as_ref().is_some_and(|g| g.steam_appid().is_some()))
}

/// Whether the command must leave the data root exactly as it is, so the CLI skips `Core::start`
/// and the progress listener (migrations, the startup cleanup, backup exclusions, session and job
/// re-adoption): a leak check (`doctor --leaks`/`--kill-leaks` without `--reindex`), which runs
/// after every Wine command on any root (Finding 32). It starts no job, so it loses no progress.
fn leaves_root_untouched(c: &Command) -> bool {
    matches!(c, Command::Doctor(a) if (a.leaks || a.kill_leaks) && !a.reindex)
}

/// Parses the command line (clap's own errors carry exit code 2; `--help`/`--version` 0).
pub fn parse<I, T>(args: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    Cli::try_parse_from(args)
}

/// The exit code for a clap error: 0 for `--help`/`--version`, 2 for usage errors.
pub fn clap_exit_code(e: &clap::Error) -> u8 {
    if e.use_stderr() {
        exit::USAGE
    } else {
        exit::OK
    }
}

/// Exit code and `error=` for a failed command.
pub fn error_code(e: &CoreError) -> u8 {
    if wintomac_core::is_not_implemented(e) {
        exit::NOT_IMPLEMENTED
    } else {
        e.kind.exit_code()
    }
}

/// Runs a parsed command against `core`.
pub async fn execute(cli: Cli, core: Arc<dyn CoreApi>, opts: RunOptions) -> CliOutput {
    if opts.progress {
        // The CLI is the core's only client in this process; its "UI" is stderr. It reduces
        // nothing, so it asks for no snapshot.
        let _ = core.listen(Arc::new(print_progress)).await;
    }
    let json = cli.json;
    match cmd::dispatch(cli.command, core.as_ref()).await {
        Ok(done) => CliOutput {
            stdout: done.report.render(json),
            stderr: done.stderr,
            code: done.code,
            report: done.report,
        },
        Err(e) => {
            let mut report = Report::new();
            report
                .kv("error", wintomac_core::cli_error_key(&e))
                .kv("message", e.message.as_str());
            if let Some(space) = e.space {
                report
                    .kv("required_bytes", space.required.0)
                    .kv("available_bytes", space.available.0);
            }
            let mut stderr = format!("jmac: {}\n", e.message);
            if let Some(d) = &e.detail {
                stderr.push_str(&format!("jmac: detail: {d}\n"));
            }
            CliOutput {
                stdout: report.render(json),
                stderr,
                code: error_code(&e),
                report,
            }
        }
    }
}

/// Parses and runs `args` (`args[0]` is the program name), as the binary does.
pub async fn run_args<I, T>(args: I, core: Arc<dyn CoreApi>, opts: RunOptions) -> CliOutput
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    match parse(args) {
        Ok(cli) => execute(cli, core, opts).await,
        Err(e) => {
            let code = clap_exit_code(&e);
            let text = e.render().to_string();
            let (stdout, stderr) = if code == exit::OK {
                (text, String::new())
            } else {
                (String::new(), text)
            };
            CliOutput {
                stdout,
                stderr,
                code,
                report: Report::new(),
            }
        }
    }
}

/// Human progress on stderr (never part of the output contract).
fn print_progress(e: CoreEvent) {
    if let Some(line) = progress_line(e) {
        let _ = writeln!(std::io::stderr(), "{line}");
    }
}

/// The line [`print_progress`] prints for an event, if it prints one.
fn progress_line(e: CoreEvent) -> Option<String> {
    Some(match e {
        CoreEvent::Job(JobEvent::Started { job, label, .. }) => format!("[job {job}] {label}"),
        // The core's own label, ids and paths included; the app shows the title instead.
        CoreEvent::Job(JobEvent::Step {
            job,
            step,
            of,
            label,
            ..
        }) => format!("[job {job}] step {step}/{of}: {label}"),
        CoreEvent::Job(JobEvent::Progress {
            job,
            done,
            total: Some(total),
            phase,
            ..
        }) if total.0 > 0 => format!(
            "[job {job}] {phase} {}%",
            done.0.saturating_mul(100) / total.0
        ),
        // Why this run takes longer: the client is restarted first (§7.2 "Displays").
        CoreEvent::Notice(n) if n.code == NoticeCode::SteamRestartForDisplays => {
            format!("[steam] {}", n.message)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one notice the CLI prints (interfaces/cli.md): why a `run` takes longer when the
    /// Steam client is restarted for a display change, as one line with the core's message as it
    /// is. Every other notice stays the app's.
    #[test]
    fn the_display_restart_notice_is_one_steam_line_on_stderr() {
        use wintomac_core::model::{Notice, NoticeLevel};
        let notice = |code| {
            CoreEvent::Notice(Notice {
                level: NoticeLevel::Info,
                code,
                message: "The main display changed while Steam (Windows) was running: \
                          restarting Steam so the game sees the current displays"
                    .to_owned(),
            })
        };
        let line = progress_line(notice(NoticeCode::SteamRestartForDisplays)).unwrap();
        assert_eq!(
            line,
            "[steam] The main display changed while Steam (Windows) was running: restarting \
             Steam so the game sees the current displays"
        );
        assert!(!line.contains("  ") && !line.contains('\n'), "{line:?}");
        assert_eq!(progress_line(notice(NoticeCode::SteamClientRestart)), None);
    }

    /// WP-4.5.2 (G11): a CLI started through `$DATA/bin/jmac`, or through
    /// `~/.local/bin/jmac` → that, runs again as the binary both lead to; the binary itself
    /// (or a missing path) does not.
    #[test]
    fn a_cli_started_through_a_link_runs_as_its_real_binary() {
        let t = tempfile::tempdir().unwrap();
        let macos = t.path().join("jmac.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("wintomac-app");
        std::fs::write(&exe, "binary").unwrap();
        let real = std::fs::canonicalize(&exe).unwrap();
        let bin = t.path().join("data/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let link = bin.join("jmac");
        std::os::unix::fs::symlink(&exe, &link).unwrap();
        let user = t.path().join("home/.local/bin");
        std::fs::create_dir_all(&user).unwrap();
        let user_link = user.join("jmac");
        std::os::unix::fs::symlink(&link, &user_link).unwrap();
        assert_eq!(through_link(&link), Some(real.clone()));
        assert_eq!(through_link(&user_link), Some(real.clone()));
        assert_eq!(through_link(&real), None);
        assert_eq!(through_link(&t.path().join("missing")), None);
        // Still the CLI under the link's name.
        for name in [&link, &user_link] {
            assert!(
                cli_args([name.clone().into_os_string()]).is_some(),
                "{name:?}"
            );
        }
    }

    #[test]
    fn only_a_run_of_a_steam_title_can_leave_the_client_up() {
        let cmd = |args: &[&str]| parse(args).unwrap().command;
        assert!(may_start_client(&cmd(&["jmac", "run", "steam:588430"])));
        assert!(!may_start_client(&cmd(&["jmac", "run", "--exe", "/x.exe"])));
        assert!(!may_start_client(&cmd(&["jmac", "game", "list"])));
    }

    #[test]
    fn a_leak_check_skips_the_start_up_recovery() {
        let cmd = |args: &[&str]| parse(args).unwrap().command;
        assert!(leaves_root_untouched(&cmd(&["jmac", "doctor", "--leaks"])));
        assert!(leaves_root_untouched(&cmd(&[
            "jmac",
            "doctor",
            "--kill-leaks"
        ])));
        assert!(!leaves_root_untouched(&cmd(&["jmac", "doctor"])));
        assert!(!leaves_root_untouched(&cmd(&[
            "jmac",
            "doctor",
            "--leaks",
            "--reindex"
        ])));
        assert!(!leaves_root_untouched(&cmd(&["jmac", "game", "list"])));
    }
}
