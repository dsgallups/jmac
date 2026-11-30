//! The native menu bar (ARCHITECTURE §16.1):
//!
//! - jmac ▸ About, Settings… (⌘,), Services, Hide, Hide Others, Show All, Quit
//! - File ▸ Add Game… (⌘O), Run Installer…, Close Window
//! - Edit ▸ the standard items (WKWebView text fields need them for ⌘C/⌘V/⌘Z)
//! - Library ▸ Refresh (⌘R), Find (⌘F)
//! - Window ▸ Minimize, Zoom, Bring All to Front (the system's Window menu)
//! - Help ▸ Copy Diagnostics (the system's Help menu, with its search field)
//!
//! The app's own items are [`MenuAction`]s. A click is not handled here: it goes to the UI as
//! `AppEvent::Menu` over the app-event channel, and the UI does what the item says (navigate,
//! open the picker, copy diagnostics), the same way as a button in the window. The predefined
//! items (Quit, Hide, Edit, Window) are AppKit's own.

use crate::state::AppState;
use serde::{Deserialize, Serialize};
use tauri::menu::{
    AboutMetadata, Menu, MenuBuilder, MenuItemBuilder, MenuItemKind, Submenu, SubmenuBuilder,
};
use tauri::{AppHandle, Manager, Runtime};

/// An item of the menu bar that the UI acts on. Id-like (a closed set of names), so it goes both
/// ways over IPC: out in `AppEvent::Menu`, in to `selftest_menu`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum MenuAction {
    /// jmac ▸ Settings… (⌘,)
    Settings,
    /// File ▸ Add Game… (⌘O)
    AddGame,
    /// File ▸ Run Installer…
    RunInstaller,
    /// Library ▸ Refresh (⌘R)
    Refresh,
    /// Library ▸ Find (⌘F)
    Find,
    /// Help ▸ Copy Diagnostics
    CopyDiagnostics,
}

impl MenuAction {
    pub const ALL: [MenuAction; 6] = [
        MenuAction::Settings,
        MenuAction::AddGame,
        MenuAction::RunInstaller,
        MenuAction::Refresh,
        MenuAction::Find,
        MenuAction::CopyDiagnostics,
    ];

    /// The menu item id.
    pub fn id(self) -> &'static str {
        match self {
            MenuAction::Settings => "settings",
            MenuAction::AddGame => "add-game",
            MenuAction::RunInstaller => "run-installer",
            MenuAction::Refresh => "library-refresh",
            MenuAction::Find => "library-find",
            MenuAction::CopyDiagnostics => "copy-diagnostics",
        }
    }

    pub fn from_id(id: &str) -> Option<MenuAction> {
        MenuAction::ALL.into_iter().find(|a| a.id() == id)
    }

    /// The item's title (Apple's style: an ellipsis when it asks for more input).
    pub fn label(self) -> &'static str {
        match self {
            MenuAction::Settings => "Settings…",
            MenuAction::AddGame => "Add Game…",
            MenuAction::RunInstaller => "Run Installer…",
            MenuAction::Refresh => "Refresh",
            MenuAction::Find => "Find",
            MenuAction::CopyDiagnostics => "Copy Diagnostics",
        }
    }

    /// The key equivalent (§16.1), in Tauri's accelerator syntax.
    pub fn accelerator(self) -> Option<&'static str> {
        match self {
            MenuAction::Settings => Some("CmdOrCtrl+,"),
            MenuAction::AddGame => Some("CmdOrCtrl+O"),
            MenuAction::Refresh => Some("CmdOrCtrl+R"),
            MenuAction::Find => Some("CmdOrCtrl+F"),
            MenuAction::RunInstaller | MenuAction::CopyDiagnostics => None,
        }
    }

    /// The top-level menu the item sits in.
    pub fn submenu(self) -> &'static str {
        match self {
            MenuAction::Settings => APP_MENU,
            MenuAction::AddGame | MenuAction::RunInstaller => "File",
            MenuAction::Refresh | MenuAction::Find => "Library",
            MenuAction::CopyDiagnostics => "Help",
        }
    }
}

/// The application menu's title (macOS shows the bundle name there in any case).
pub const APP_MENU: &str = "jmac";

/// The top-level menus, in order.
pub const SUBMENUS: [&str; 6] = [APP_MENU, "File", "Edit", "Library", "Window", "Help"];

/// Builds the menu bar.
pub fn build<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let item = |a: MenuAction| {
        let mut b = MenuItemBuilder::with_id(a.id(), a.label());
        if let Some(acc) = a.accelerator() {
            b = b.accelerator(acc);
        }
        b.build(app)
    };
    let pkg = app.package_info();
    let version = pkg.version.to_string();
    let about = AboutMetadata {
        name: Some("jmac".into()),
        version: Some(version),
        copyright: Some("Free software under GPL-3.0-or-later".into()),
        ..AboutMetadata::default()
    };
    let wintomac = SubmenuBuilder::new(app, APP_MENU)
        .about_with_text("About jmac", Some(about))
        .separator()
        .item(&item(MenuAction::Settings)?)
        .separator()
        .services()
        .separator()
        .hide_with_text("Hide jmac")
        .hide_others()
        .show_all()
        .separator()
        .quit_with_text("Quit jmac")
        .build()?;
    let file = SubmenuBuilder::new(app, "File")
        .item(&item(MenuAction::AddGame)?)
        .item(&item(MenuAction::RunInstaller)?)
        .separator()
        .close_window()
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let library = SubmenuBuilder::new(app, "Library")
        .item(&item(MenuAction::Refresh)?)
        .item(&item(MenuAction::Find)?)
        .build()?;
    let window = SubmenuBuilder::new(app, "Window")
        .minimize()
        .maximize_with_text("Zoom")
        .separator()
        .bring_all_to_front()
        .build()?;
    let help = SubmenuBuilder::new(app, "Help")
        .item(&item(MenuAction::CopyDiagnostics)?)
        .build()?;
    // The system's Window menu (lists the windows) and Help menu (adds the search field).
    #[cfg(target_os = "macos")]
    {
        window.set_as_windows_menu_for_nsapp()?;
        help.set_as_help_menu_for_nsapp()?;
    }
    MenuBuilder::new(app)
        .items(&[&wintomac, &file, &edit, &library, &window, &help])
        .build()
}

/// A click on one of the app's items (`on_menu_event`). Predefined items never get here.
pub fn on_event<R: Runtime>(app: &AppHandle<R>, id: &str) {
    match MenuAction::from_id(id) {
        Some(action) => dispatch(app, action),
        None => log::debug!("menu item {id} has no app action"),
    }
}

/// Sends `action` to the UI. Returns whether a window took it.
pub fn send<R: Runtime>(app: &AppHandle<R>, action: MenuAction) -> bool {
    let sent = app
        .try_state::<AppState>()
        .is_some_and(|state| state.app_events.menu(action));
    if !sent {
        log::info!("menu {}: no window is listening", action.id());
    }
    sent
}

/// A click: sends `action` to the UI and brings the window forward (it may be minimised or
/// hidden while the menu bar is still there).
pub fn dispatch<R: Runtime>(app: &AppHandle<R>, action: MenuAction) {
    send(app, action);
    if let Some(w) = app.get_webview_window(crate::MAIN_WINDOW) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// One app item of the installed menu bar, read back from AppKit (the `ui` self-test checks
/// §16.1's items against it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MenuEntry {
    /// The top-level menu (`File`).
    pub submenu: String,
    /// The item id (`add-game`).
    pub id: String,
    /// The title as shown (`Add Game…`).
    pub text: String,
}

/// The app's items in the installed menu bar (predefined items are left out).
pub fn installed<R: Runtime>(app: &AppHandle<R>) -> Vec<MenuEntry> {
    let Some(menu) = app.menu() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for top in menu.items().unwrap_or_default() {
        if let MenuItemKind::Submenu(sub) = top {
            collect(&sub, &mut out);
        }
    }
    out
}

fn collect<R: Runtime>(sub: &Submenu<R>, out: &mut Vec<MenuEntry>) {
    let title = sub.text().unwrap_or_default();
    for kind in sub.items().unwrap_or_default() {
        match kind {
            MenuItemKind::MenuItem(i) => out.push(MenuEntry {
                submenu: title.clone(),
                id: i.id().0.clone(),
                text: i.text().unwrap_or_default(),
            }),
            MenuItemKind::Submenu(s) => collect(&s, out),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn menu_actions_have_unique_ids_that_round_trip() {
        let ids: BTreeSet<&str> = MenuAction::ALL.iter().map(|a| a.id()).collect();
        assert_eq!(ids.len(), MenuAction::ALL.len());
        for a in MenuAction::ALL {
            assert_eq!(MenuAction::from_id(a.id()), Some(a));
            assert!(SUBMENUS.contains(&a.submenu()), "{a:?}");
        }
        assert_eq!(MenuAction::from_id("quit"), None);
        assert_eq!(MenuAction::from_id(""), None);
    }

    /// ARCHITECTURE §16.1 "Native menu bar", item by item.
    #[test]
    fn menu_matches_the_native_ux_rules() {
        let spec: Vec<(&str, &str, Option<&str>)> = MenuAction::ALL
            .iter()
            .map(|a| (a.submenu(), a.label(), a.accelerator()))
            .collect();
        assert_eq!(
            spec,
            vec![
                ("jmac", "Settings…", Some("CmdOrCtrl+,")),
                ("File", "Add Game…", Some("CmdOrCtrl+O")),
                ("File", "Run Installer…", None),
                ("Library", "Refresh", Some("CmdOrCtrl+R")),
                ("Library", "Find", Some("CmdOrCtrl+F")),
                ("Help", "Copy Diagnostics", None),
            ]
        );
        assert_eq!(
            SUBMENUS,
            ["jmac", "File", "Edit", "Library", "Window", "Help"]
        );
    }

    #[test]
    fn menu_action_ipc_shape_is_camel_case() {
        assert_eq!(
            serde_json::to_value(MenuAction::CopyDiagnostics).unwrap(),
            "copyDiagnostics"
        );
        assert_eq!(
            serde_json::from_str::<MenuAction>(r#""addGame""#).unwrap(),
            MenuAction::AddGame
        );
        assert!(serde_json::from_str::<MenuAction>(r#""quit""#).is_err());
    }
}
