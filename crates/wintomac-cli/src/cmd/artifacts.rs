//! `wintomac artifacts list | install <id> [--refetch] | import-local <dir> | verify <id>|--all |
//! uninstall <id> [--preview]`.
//!
//! Owner: WP-1.1 (Team Store). Keys: `docs/design/interfaces/cli.md` "artifacts".

use super::{CmdResult, Done, abs_path, count, job_result, ms, print_preview};
use crate::cli::ArtifactsCmd;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::DoctorOptions;

pub(crate) async fn run(c: ArtifactsCmd, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match c {
        ArtifactsCmd::List => {
            let list = core.artifacts_list().await?;
            // §16.5: `installed=`, `leaks=`, `staging_leftovers=` print here and in `doctor`.
            let d = core.doctor(DoctorOptions::default()).await?;
            r.kv(
                "installed",
                count(list.iter().filter(|a| a.state.is_installed()).count()),
            )
            .kv("leaks", count(d.leaks.len()))
            .kv("staging_leftovers", d.staging_leftovers)
            .kv("count", count(list.len()));
            for (i, a) in list.iter().enumerate() {
                r.kv(format!("artifact[{i}].id"), a.id.as_str())
                    .kv(format!("artifact[{i}].kind"), a.kind.as_str())
                    .kv(format!("artifact[{i}].version"), a.version.as_str())
                    .kv(format!("artifact[{i}].state"), a.state.key())
                    .opt(format!("artifact[{i}].sha8"), a.sha256.map(|d| d.sha8()))
                    .opt(format!("artifact[{i}].size_bytes"), a.size.map(|b| b.0))
                    .kv(format!("artifact[{i}].referents"), a.referents);
            }
            Ok(Done::ok(r))
        }
        ArtifactsCmd::Install { id, refetch } => {
            let x = job_result!(core, core.artifact_install(id, refetch), ArtifactInstall);
            r.kv("artifact", x.artifact.id.as_str())
                .kv("version", x.artifact.version.as_str())
                .kv("sha256", x.artifact.sha256.to_hex())
                .kv("state", "installed")
                .kv("already_installed", x.already_installed)
                .kv("fetched_bytes", x.fetched.0)
                .kv("elapsed_ms", ms(x.elapsed));
            Ok(Done::ok(r))
        }
        ArtifactsCmd::ImportLocal { dir } => {
            let dir = abs_path(&dir)?;
            let x = job_result!(core, core.artifacts_import_local(dir), ImportLocal);
            r.kv("imported", count(x.imported.len()))
                .kv("skipped", x.skipped)
                .kv("unknown", x.unknown)
                .kv("installed", x.installed)
                .kv("elapsed_ms", ms(x.elapsed));
            for (i, a) in x.imported.iter().enumerate() {
                r.kv(format!("artifact[{i}]"), a.id.as_str());
            }
            Ok(Done::ok(r))
        }
        ArtifactsCmd::Verify(v) => {
            let x = match v.id {
                Some(id) => job_result!(core, core.artifact_verify(id), Verify),
                None => job_result!(core, core.artifacts_verify_all(), Verify),
            };
            r.kv("checked", x.checked).kv("bad", count(x.bad.len()));
            for (i, b) in x.bad.iter().enumerate() {
                r.kv(format!("bad_artifact[{i}]"), b.as_str());
            }
            Ok(Done::ok_if(r, x.bad.is_empty()))
        }
        ArtifactsCmd::Uninstall { id, preview: true } => {
            let p = core.artifact_uninstall_preview(id.clone()).await?;
            r.kv("artifact", id.as_str())
                .kv("removable", p.blockers.is_empty());
            print_preview(&mut r, &p);
            Ok(Done::ok(r))
        }
        ArtifactsCmd::Uninstall { id, preview: false } => {
            let x = job_result!(core, core.artifact_uninstall(id.clone()), Removal);
            r.kv("artifact", id.as_str())
                .kv("removed", x.removed > 0)
                .kv("freed_bytes", x.freed.0);
            Ok(Done::ok(r))
        }
    }
}
