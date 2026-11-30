//! Native alerts and pickers through the dialog plugin, called from Rust only (no dialog
//! permission is granted to JavaScript; ARCHITECTURE §16.4): the "window keeps crashing" alert,
//! the destructive-action confirmation and the open panel.

use serde::Deserialize;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_dialog::{Dialog, MessageDialogButtons, MessageDialogKind};

/// The dialog plugin, when it is registered (it is not in the command tests' mock app).
fn dialog<R: Runtime>(app: &AppHandle<R>) -> Option<Dialog<R>> {
    app.try_state::<Dialog<R>>().map(|d| d.inner().clone())
}

/// "The window keeps crashing" (after the reload policy gave up, `webview.rs`).
pub fn keeps_crashing<R: Runtime>(app: &AppHandle<R>) {
    if let Some(d) = dialog(app) {
        d.message(
            "The jmac window stopped working several times in a row. \
             Quit jmac and open it again. Your games keep running.",
        )
        .title("jmac")
        .kind(MessageDialogKind::Error)
        .show(|_| {});
    }
}

/// A destructive action to confirm (`confirm_destructive`, §16.1 "native alerts for destructive
/// or crash prompts"). The UI sends its catalog copy; the alert offers `confirm` and Cancel.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfirmPrompt {
    /// The alert's title ("Uninstall DXMT 0.80?").
    pub title: String,
    /// What happens, and what is kept.
    pub message: String,
    /// The destructive button's label ("Uninstall").
    pub confirm: String,
}

/// Longest text accepted in an alert field (the UI sends a sentence or two).
const MAX_ALERT_TEXT: usize = 1024;

fn clip(s: &str) -> String {
    s.chars().take(MAX_ALERT_TEXT).collect()
}

/// Shows a native warning alert with `confirm` and Cancel; `true` only on `confirm`. Without the
/// dialog plugin (the command tests' mock app) nothing is confirmed.
pub async fn confirm<R: Runtime>(app: &AppHandle<R>, p: &ConfirmPrompt) -> bool {
    let Some(d) = dialog(app) else {
        return false;
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    d.message(clip(&p.message))
        .title(clip(&p.title))
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            clip(&p.confirm),
            "Cancel".into(),
        ))
        .show(move |ok| {
            let _ = tx.send(ok);
        });
    rx.await.unwrap_or(false)
}

/// What the user is asked to pick (`pick_path`). The core validates whatever comes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PickKind {
    /// A Windows program to add (`game_add_local`).
    Executable,
    /// A Windows installer to run (`game_run_installer`).
    Installer,
    /// Apple's Game Porting Toolkit disk image (`d3dmetal_import`).
    Dmg,
    /// A folder (a Steam library to adopt, a library folder).
    Folder,
}

/// Shows the native picker and resolves with the chosen path, or `None` on cancel.
pub async fn pick<R: Runtime>(app: &AppHandle<R>, kind: PickKind) -> Option<String> {
    let d = dialog(app)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let builder = d.file().set_can_create_directories(false);
    let done = move |p: Option<tauri_plugin_dialog::FilePath>| {
        let _ = tx.send(p.and_then(|p| p.into_path().ok()));
    };
    match kind {
        PickKind::Executable => builder
            .set_title("Add a Windows game")
            .add_filter("Windows program", &["exe"])
            .pick_file(done),
        PickKind::Installer => builder
            .set_title("Run a Windows installer")
            .add_filter("Windows installer", &["exe", "msi"])
            .pick_file(done),
        PickKind::Dmg => builder
            .set_title("Choose the Game Porting Toolkit disk image")
            .add_filter("Disk image", &["dmg"])
            .pick_file(done),
        PickKind::Folder => builder.pick_folder(done),
    }
    rx.await
        .ok()
        .flatten()
        .map(|p| p.to_string_lossy().into_owned())
}
