//! Command dispatch and the helpers every handler shares.
//!
//! Owner: Core (WP-0.3). This root is pre-declared in M0; each domain owns its
//! `cmd/<domain>.rs`. A handler calls `CoreApi`, then prints the keys frozen in
//! `docs/design/interfaces/cli.md`. Values come from the types' `key()` methods, never from serde.

mod artifacts;
mod bench;
mod canary;
mod controllers;
mod d3dmetal;
mod diag;
mod doctor;
mod export;
mod export_prepare;
mod game;
mod library_folder;
mod onboard;
mod plan;
mod prefix;
mod recipe;
mod replay;
mod run;
mod sessions;
mod steam;
mod storage;
mod template;
mod uninstall;
mod update;

use crate::cli::Command;
use crate::exit;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::{
    ChainStepView, ExplainedValue, JobDone, JobIdDto, JobResult, ScanView, UninstallPreview,
};
use wintomac_core::model::{Bitness, CoreError, GfxApi, Millis, Rejection};

/// A finished command: what to print and the exit code.
pub(crate) struct Done {
    pub(crate) report: Report,
    pub(crate) code: u8,
    /// Human notes for stderr.
    pub(crate) stderr: String,
}

impl Done {
    pub(crate) fn ok(report: Report) -> Done {
        Done {
            report,
            code: exit::OK,
            stderr: String::new(),
        }
    }

    /// Exit 1 (but the keys are still printed) unless `ok`.
    pub(crate) fn ok_if(report: Report, ok: bool) -> Done {
        Done {
            report,
            code: if ok { exit::OK } else { exit::FAILURE },
            stderr: String::new(),
        }
    }

    pub(crate) fn with_code(report: Report, code: u8, stderr: impl Into<String>) -> Done {
        Done {
            report,
            code,
            stderr: stderr.into(),
        }
    }
}

pub(crate) type CmdResult = Result<Done, CoreError>;

pub(crate) async fn dispatch(cmd: Command, core: &dyn CoreApi) -> CmdResult {
    match cmd {
        Command::Doctor(a) => doctor::run(a, core).await,
        Command::Artifacts(c) => artifacts::run(c, core).await,
        Command::Onboard => onboard::run(core).await,
        Command::Template(c) => template::run(c, core).await,
        Command::Prefix(c) => prefix::run(c, core).await,
        Command::Game(c) => game::run(c, core).await,
        Command::Plan(a) => plan::run(a, core).await,
        Command::Run(a) => run::run(a, core).await,
        Command::Sessions(a) => sessions::run(a, core).await,
        Command::Canary(a) => canary::run(a, core).await,
        Command::Controllers(c) => controllers::run(c, core).await,
        Command::Steam(c) => steam::run(c, core).await,
        Command::Storage(c) => storage::run(c, core).await,
        Command::LibraryFolder(c) => library_folder::run(c, core).await,
        Command::Update(c) => update::run(c, core).await,
        Command::Uninstall(a) => uninstall::run(a, core).await,
        Command::D3dmetal(c) => d3dmetal::run(c, core).await,
        Command::Recipe(c) => recipe::run(c, core).await,
        Command::Export(a) => export::run(a, core).await,
        Command::ExportPrepare(a) => export_prepare::run(a, core).await,
        Command::Bench(c) => bench::run(c, core).await,
        Command::Replay(a) => replay::run(a, core).await,
        Command::Diag(c) => diag::run(c, core).await,
    }
}

/// Waits for a job the handler started.
pub(crate) async fn wait(core: &dyn CoreApi, job: JobIdDto) -> Result<JobDone, CoreError> {
    core.job_wait(job.job).await
}

/// The error for a job that returned the wrong kind of result (a core bug).
pub(crate) fn unexpected(expected: &str, got: &JobResult) -> CoreError {
    CoreError::internal(format!("expected a {expected} result, got {}", got.name()))
}

/// Starts a job, waits, and unwraps the expected `JobResult` variant.
macro_rules! job_result {
    ($core:expr, $start:expr, $variant:ident) => {{
        let job = $start.await?;
        match $crate::cmd::wait($core, job).await?.result {
            wintomac_core::api::JobResult::$variant(r) => r,
            other => return Err($crate::cmd::unexpected(stringify!($variant), &other)),
        }
    }};
}
pub(crate) use job_result;

/// A user-given path, made absolute against the working directory (the core takes absolute
/// UTF-8 paths only).
pub(crate) fn abs_path(p: &str) -> Result<String, CoreError> {
    let abs = std::path::absolute(p)
        .map_err(|e| CoreError::invalid_input(format!("Bad path {p:?}: {e}")))?;
    abs.into_os_string()
        .into_string()
        .map_err(|_| CoreError::invalid_input(format!("Path {p:?} is not UTF-8")))
}

pub(crate) fn ms(m: Millis) -> u64 {
    m.0
}

pub(crate) fn bitness_key(b: Bitness) -> &'static str {
    b.as_str()
}

pub(crate) fn api_key(a: GfxApi) -> &'static str {
    a.as_str()
}

/// `chain[i]=<renderer>`, `chain[i].layer=`, `chain[i].vulkan_driver=` (§16.5 `chain[N]=`).
pub(crate) fn print_chain(r: &mut Report, chain: &[ChainStepView]) {
    for (i, c) in chain.iter().enumerate() {
        r.kv(format!("chain[{i}]"), c.renderer.as_str())
            .kv(format!("chain[{i}].layer"), c.layer.key())
            .opt(
                format!("chain[{i}].vulkan_driver"),
                c.vulkan_driver.as_ref().map(|v| v.to_string()),
            );
    }
}

/// `<key>=<value>`, `<key>.layer=`, `<key>.origin=<file>#<key>` per effective value.
pub(crate) fn print_values(r: &mut Report, values: &[ExplainedValue]) {
    for v in values {
        r.kv(v.key.as_str(), v.value.as_str())
            .kv(format!("{}.layer", v.key), v.layer.key())
            .kv(
                format!("{}.origin", v.key),
                format!("{}#{}", v.origin.file, v.origin.key),
            );
    }
}

/// `rejected[i].renderer=`, `rejected[i].reason=`.
pub(crate) fn print_rejections(r: &mut Report, rejections: &[Rejection]) {
    for (i, x) in rejections.iter().enumerate() {
        r.kv(format!("rejected[{i}].renderer"), x.renderer.as_str())
            .kv(format!("rejected[{i}].reason"), x.reason.key());
    }
}

/// The scan keys shared by `game scan` and `steam scan` (§16.5 `drm=`, `redists=`).
pub(crate) fn print_scan(r: &mut Report, s: &ScanView) {
    r.opt("api", s.api.map(api_key))
        .opt("bitness", s.bitness.map(bitness_key))
        .opt("engine", s.engine.clone())
        .kv("drm", s.drm.key())
        .opt("anticheat", s.anticheat.clone())
        .opt("launcher", s.launcher.clone())
        .kv("redists", s.redists.join(","))
        .kv("manifest_only", s.manifest_only);
}

/// `item[i].kind/label/size_bytes/keep`, `blocker[i]=`, `total_bytes=`.
pub(crate) fn print_preview(r: &mut Report, p: &UninstallPreview) {
    r.kv("total_bytes", p.total.0);
    for (i, it) in p.items.iter().enumerate() {
        r.kv(format!("item[{i}].kind"), it.kind.key())
            .kv(format!("item[{i}].label"), it.label.as_str())
            .kv(format!("item[{i}].size_bytes"), it.size.0)
            .kv(format!("item[{i}].keep"), it.keep);
    }
    for (i, b) in p.blockers.iter().enumerate() {
        r.kv(format!("blocker[{i}]"), b.as_str());
    }
}

pub(crate) fn count(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}
