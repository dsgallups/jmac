//! `wintomac prefix create <game-id> | --scratch <name> [--runtime <id>] | list | snapshot <id> |
//! snapshots <id> | rollback <id> <snap> | reset <id> [--keep-saves] | delete <id> [--keep-saves]`.
//!
//! Owner: WP-1.2 (Team Runtime), WP-3.3 in M3. Keys: `docs/design/interfaces/cli.md` "prefix".

use super::{CmdResult, Done, count, job_result, ms};
use crate::cli::PrefixCmd;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::{PrefixChanged, PrefixCreateRequest, PrefixCreateTarget, PrefixTarget};
use wintomac_core::model::CoreError;

fn target(id: &str) -> Result<PrefixTarget, CoreError> {
    id.parse::<PrefixTarget>().map_err(CoreError::from)
}

fn changed(r: &mut Report, c: &PrefixChanged) {
    r.kv("prefix", c.prefix.as_str())
        .kv("action", c.action.key())
        .opt("snapshot", c.snapshot.clone())
        .kv("kept_saves", c.kept_saves);
}

pub(crate) async fn run(c: PrefixCmd, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match c {
        PrefixCmd::Create(a) => {
            let target = match (a.game, a.scratch) {
                (Some(g), _) => PrefixCreateTarget::Game(g),
                (None, Some(name)) => PrefixCreateTarget::Scratch(name),
                (None, None) => return Err(CoreError::invalid_input("Name a game or --scratch")),
            };
            let req = PrefixCreateRequest {
                target,
                runtime: a.runtime,
            };
            let p = job_result!(core, core.prefix_create(req), PrefixCreated);
            r.kv("prefix", p.prefix.as_str())
                .kv("runtime", p.runtime.as_str())
                .kv("template", p.template.to_string())
                .kv("elapsed_ms", ms(p.elapsed));
        }
        PrefixCmd::List => {
            let list = core.prefixes_list().await?;
            r.kv("count", count(list.len()));
            for (i, p) in list.iter().enumerate() {
                r.kv(format!("prefix[{i}].id"), p.id.as_str())
                    .kv(format!("prefix[{i}].role"), p.role.key())
                    .opt(
                        format!("prefix[{i}].game"),
                        p.game.as_ref().map(|g| g.to_string()),
                    )
                    .kv(format!("prefix[{i}].runtime"), p.runtime.as_str())
                    .opt(
                        format!("prefix[{i}].template"),
                        p.template.as_ref().map(|t| t.to_string()),
                    )
                    .kv(format!("prefix[{i}].sync"), p.sync.key())
                    .kv(format!("prefix[{i}].size_bytes"), p.size.0);
            }
        }
        PrefixCmd::Snapshot { id } => {
            let c = job_result!(core, core.prefix_snapshot(target(&id)?), PrefixChanged);
            changed(&mut r, &c);
        }
        PrefixCmd::Snapshots { id } => {
            let list = core.snapshots_list(target(&id)?).await?;
            r.kv("count", count(list.len()));
            for (i, s) in list.iter().enumerate() {
                r.kv(format!("snapshot[{i}].id"), s.id.as_str())
                    .kv(format!("snapshot[{i}].created"), s.created.as_str())
                    .kv(format!("snapshot[{i}].size_bytes"), s.size.0)
                    .kv(format!("snapshot[{i}].last_good"), s.last_good);
            }
        }
        PrefixCmd::Rollback { id, snap } => {
            let c = job_result!(
                core,
                core.prefix_rollback(target(&id)?, snap),
                PrefixChanged
            );
            changed(&mut r, &c);
        }
        PrefixCmd::Reset { id, keep_saves } => {
            let c = job_result!(
                core,
                core.prefix_reset(target(&id)?, keep_saves),
                PrefixChanged
            );
            changed(&mut r, &c);
        }
        PrefixCmd::Delete { id, keep_saves } => {
            let c = job_result!(
                core,
                core.prefix_delete(target(&id)?, keep_saves),
                PrefixChanged
            );
            changed(&mut r, &c);
        }
    }
    Ok(Done::ok(r))
}

#[cfg(test)]
mod tests {
    use crate::{RunOptions, run_args};
    use std::sync::Arc;
    use wintomac_core::{Core, CoreApi, CoreConfig};

    async fn on(core: Arc<dyn CoreApi>, args: &[&str]) -> crate::CliOutput {
        let argv = std::iter::once("jmac").chain(args.iter().copied());
        run_args(argv, core, RunOptions::default()).await
    }

    /// On the product core over an empty data root: `prefix list` answers (no Wine needed), a
    /// missing prefix is `not_found` (exit 1), `reset` (WP-3.3) needs the supervisor for its
    /// template like `prefix create` (exit 3 on this core, which has none), and nothing is created
    /// on disk by any of them.
    #[tokio::test]
    async fn product_core_answers_without_wine() {
        let tmp = tempfile::tempdir().unwrap();
        let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(tmp.path())));
        let out = on(core.clone(), &["prefix", "list"]).await;
        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        assert_eq!(out.stdout, "count=0\n");
        for args in [
            &["prefix", "snapshot", "steam:967460"][..],
            &["prefix", "snapshots", "g-red-eclipse-2-67e29fb3"],
            &["prefix", "rollback", "steam:967460", "last-good"],
            &["prefix", "delete", "g-hello64-67e29fb3"],
        ] {
            let out = on(core.clone(), args).await;
            assert_eq!(out.code, 1, "{args:?}: {}{}", out.stdout, out.stderr);
            assert!(out.stdout.contains("error=not_found"), "{}", out.stdout);
        }
        let out = on(core, &["prefix", "reset", "g-x-67e29fb3", "--keep-saves"]).await;
        assert_eq!(out.code, 3, "{}", out.stdout);
        assert!(out.stderr.contains("WP-1.5"), "{}", out.stderr);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }
}
