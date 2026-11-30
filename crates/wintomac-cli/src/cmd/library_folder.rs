//! `wintomac library-folder add <dir> | list | remove <id>`.
//!
//! Owner: WP-4.10 (Team Store). Keys: `docs/design/interfaces/cli.md` "library-folder".

use super::{CmdResult, Done, abs_path, count};
use crate::cli::LibraryFolderCmd;
use crate::output::Report;
use wintomac_core::CoreApi;

pub(crate) async fn run(c: LibraryFolderCmd, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match c {
        LibraryFolderCmd::Add { dir } => {
            let f = core.library_folder_add(abs_path(&dir)?).await?;
            r.kv("library_folder", f.id.as_str())
                .kv("display", f.display.as_str())
                .kv("drive", f.drive.as_char().to_string());
        }
        LibraryFolderCmd::List => {
            let list = core.library_folders_list().await?;
            r.kv("count", count(list.len()));
            for (i, f) in list.iter().enumerate() {
                r.kv(format!("library_folder[{i}].id"), f.id.as_str())
                    .kv(format!("library_folder[{i}].display"), f.display.as_str())
                    .kv(
                        format!("library_folder[{i}].drive"),
                        f.drive.as_char().to_string(),
                    )
                    .kv(format!("library_folder[{i}].connected"), f.connected)
                    .kv(format!("library_folder[{i}].apps"), f.apps)
                    .opt(
                        format!("library_folder[{i}].free_bytes"),
                        f.free.map(|b| b.0),
                    );
            }
        }
        LibraryFolderCmd::Remove { id } => {
            core.library_folder_remove(id.clone()).await?;
            r.kv("library_folder", id).kv("removed", true);
        }
    }
    Ok(Done::ok(r))
}
