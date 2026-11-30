//! `wintomac storage report [--json] | purge archives|snapshots|caches|logs`.
//!
//! Owner: WP-4.10 (Team Store). Keys: `docs/design/interfaces/cli.md` "storage".

use super::{CmdResult, Done, count, job_result};
use crate::cli::{PurgeArg, StorageCmd};
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::{PurgeSpecDto, PurgeTargetDto};

pub(crate) async fn run(c: StorageCmd, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match c {
        StorageCmd::Report => {
            let s = core.storage_report().await?;
            r.kv("free_bytes", s.free.0)
                .kv("reserve_bytes", s.reserve.0)
                .kv("artifacts_bytes", s.artifacts.0)
                .kv("archives_bytes", s.archives.0)
                .kv("caches_bytes", s.caches.0)
                .kv("logs_bytes", s.logs.0)
                .kv("games", count(s.games.len()));
            for (i, g) in s.games.iter().enumerate() {
                r.kv(format!("game[{i}].id"), g.game.as_str())
                    .kv(format!("game[{i}].title"), g.title.as_str())
                    .kv(format!("game[{i}].files_bytes"), g.files.0)
                    .kv(format!("game[{i}].prefix_bytes"), g.prefix.0)
                    .kv(format!("game[{i}].snapshots_bytes"), g.snapshots.0);
            }
            // M4 contracts E11: every volume with the data root or a library folder on it.
            for (i, v) in s.volumes.iter().enumerate() {
                r.kv(format!("volume[{i}].mount"), v.mount.0.as_str())
                    .kv(format!("volume[{i}].free_bytes"), v.free.0)
                    .kv(format!("volume[{i}].total_bytes"), v.total.0)
                    .kv(format!("volume[{i}].data_root"), v.data_root);
            }
        }
        StorageCmd::Purge { mut targets } => {
            targets.sort();
            targets.dedup();
            let targets: Vec<PurgeTargetDto> = targets
                .into_iter()
                .map(|t| match t {
                    PurgeArg::Archives => PurgeTargetDto::Archives,
                    PurgeArg::Snapshots => PurgeTargetDto::Snapshots,
                    PurgeArg::Caches => PurgeTargetDto::Caches,
                    PurgeArg::Logs => PurgeTargetDto::Logs,
                })
                .collect();
            let names: Vec<&str> = targets.iter().map(|t| t.key()).collect();
            let purged = names.join(",");
            let x = job_result!(core, core.storage_purge(PurgeSpecDto { targets }), Removal);
            r.kv("purged", purged)
                .kv("removed", x.removed)
                .kv("freed_bytes", x.freed.0);
        }
    }
    Ok(Done::ok(r))
}
