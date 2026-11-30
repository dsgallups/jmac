//! App-level pushes to the UI that do not come from the core: deep links (ARCHITECTURE §16.4
//! "Deep links: `wintomac://launch/<id>` and `wintomac://repair-export/<id>` always land on a
//! confirmation screen"), clicks on the native menu bar (§16.1, [`crate::menu`]) and what the
//! app's quit is waiting for ([`crate::quit`], decision 25 (b)).
//!
//! The UI registers one `Channel<AppEvent>` with `app_subscribe` and gets the links that arrived
//! before it was ready (a cold start from a link). Nothing here acts on a link: the UI shows the
//! confirmation screen, and only the user's click calls `game_play` / `export_repair`. Menu clicks
//! and the quit's step are momentary: with no window listening they are dropped, never queued.

use crate::menu::MenuAction;
use serde::Serialize;
use std::sync::{Mutex, MutexGuard};
use tauri::ipc::Channel;
use wintomac_core::model::GameId;

/// The URL scheme registered in tauri.conf.json (`plugins.deep-link.desktop.schemes`).
pub const SCHEME: &str = "wintomac";

/// Longest target accepted in a link (game ids and bundle ids are far shorter).
const MAX_TARGET: usize = 200;

/// What a deep link asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DeepLinkAction {
    /// `wintomac://launch/<game-id>` (an exported app's fallback, §15).
    Launch,
    /// `wintomac://repair-export/<bundle-id>` (a linked stub whose CLI failed, §15.5).
    RepairExport,
}

/// A parsed, validated deep link, waiting for the user's confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeepLink {
    pub action: DeepLinkAction,
    /// The game id (`Launch`) or the export's bundle id (`RepairExport`).
    pub target: String,
}

/// What the app's quit waits for while the window shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum QuitStep {
    /// The Windows Steam client: a start of the app's own being cancelled, or the client's own
    /// shutdown (up to about 85 s; decision 25 (b)).
    Steam,
}

/// App-level events (one channel, registered by `app_subscribe`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AppEvent {
    DeepLink {
        link: DeepLink,
    },
    /// An item of the native menu bar was chosen (§16.1); the UI performs it.
    Menu {
        action: MenuAction,
    },
    /// The app is quitting and waits for `step` ("Quitting: stopping Steam…"); the process ends
    /// when it is done, so nothing follows it.
    Quitting {
        step: QuitStep,
    },
}

/// What `app_subscribe` returns: links that arrived before the UI subscribed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    pub pending_deep_links: Vec<DeepLink>,
}

/// Parses `wintomac://launch/<game-id>` or `wintomac://repair-export/<bundle-id>`. Anything else
/// (another scheme, another action, a malformed id, query strings, extra path segments) is refused.
pub fn parse_deep_link(url: &str) -> Option<DeepLink> {
    let rest = url.strip_prefix(SCHEME)?.strip_prefix("://")?;
    let (action, target) = rest.split_once('/')?;
    if target.is_empty()
        || target.len() > MAX_TARGET
        || target.contains(['/', '?', '#', '%', '\\'])
        || target.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let action = match action {
        "launch" => {
            target.parse::<GameId>().ok()?;
            DeepLinkAction::Launch
        }
        "repair-export" => {
            if !target
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            {
                return None;
            }
            DeepLinkAction::RepairExport
        }
        _ => return None,
    };
    Some(DeepLink {
        action,
        target: target.to_owned(),
    })
}

#[derive(Default)]
struct HubInner {
    channel: Option<Channel<AppEvent>>,
    pending: Vec<DeepLink>,
}

/// Holds the UI's app channel and the links queued before it subscribed.
#[derive(Default)]
pub struct AppEventHub {
    inner: Mutex<HubInner>,
}

/// Links kept while no UI is subscribed (a flood of `open wintomac://…` cannot grow memory).
const MAX_PENDING: usize = 16;

impl AppEventHub {
    fn lock(&self) -> MutexGuard<'_, HubInner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Registers the UI's channel (replacing a previous one, e.g. after a reload) and hands over
    /// the queued links.
    pub fn subscribe(&self, channel: Channel<AppEvent>) -> AppSnapshot {
        let mut inner = self.lock();
        inner.channel = Some(channel);
        AppSnapshot {
            pending_deep_links: std::mem::take(&mut inner.pending),
        }
    }

    /// Delivers a link to the subscribed UI, or queues it until one subscribes.
    pub fn deep_link(&self, link: DeepLink) {
        let mut inner = self.lock();
        let sent = inner
            .channel
            .as_ref()
            .is_some_and(|ch| ch.send(AppEvent::DeepLink { link: link.clone() }).is_ok());
        if !sent {
            inner.channel = None;
            if inner.pending.len() < MAX_PENDING {
                inner.pending.push(link);
            }
        }
    }

    /// Delivers a menu click to the subscribed UI. Returns whether a UI took it; a click with no
    /// window listening is dropped (it is not replayed later).
    pub fn menu(&self, action: MenuAction) -> bool {
        let mut inner = self.lock();
        let sent = inner
            .channel
            .as_ref()
            .is_some_and(|ch| ch.send(AppEvent::Menu { action }).is_ok());
        if !sent {
            inner.channel = None;
        }
        sent
    }

    /// Tells the subscribed UI what the quit waits for. Returns whether a UI took it; with no
    /// window listening it is dropped.
    pub fn quitting(&self, step: QuitStep) -> bool {
        let mut inner = self.lock();
        let sent = inner
            .channel
            .as_ref()
            .is_some_and(|ch| ch.send(AppEvent::Quitting { step }).is_ok());
        if !sent {
            inner.channel = None;
        }
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tauri::ipc::InvokeResponseBody;

    #[test]
    fn deep_links_parse_launch_and_repair_export() {
        assert_eq!(
            parse_deep_link("wintomac://launch/steam:588430"),
            Some(DeepLink {
                action: DeepLinkAction::Launch,
                target: "steam:588430".into()
            })
        );
        assert_eq!(
            parse_deep_link("wintomac://repair-export/io.github.dsgallups.jmac.lib.vkquake"),
            Some(DeepLink {
                action: DeepLinkAction::RepairExport,
                target: "io.github.dsgallups.jmac.lib.vkquake".into()
            })
        );
    }

    #[test]
    fn deep_links_refuse_everything_else() {
        for bad in [
            "",
            "wintomac://",
            "wintomac://launch/",
            "wintomac://launch/not-an-id",
            "wintomac://launch/steam:588430/extra",
            "wintomac://launch/steam:588430?x=1",
            "wintomac://launch/steam%3A588430",
            "wintomac://uninstall/steam:588430",
            "wintomac://repair-export/a b",
            "wintomac://repair-export/../../etc",
            "https://launch/steam:588430",
            "wintomacx://launch/steam:588430",
        ] {
            assert_eq!(parse_deep_link(bad), None, "{bad:?}");
        }
        let long = format!("wintomac://repair-export/{}", "a".repeat(MAX_TARGET + 1));
        assert_eq!(parse_deep_link(&long), None);
    }

    #[test]
    fn hub_queues_until_subscribed_then_pushes() {
        let hub = AppEventHub::default();
        let link = parse_deep_link("wintomac://launch/steam:588430").unwrap();
        hub.deep_link(link.clone());
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        let snap = hub.subscribe(Channel::new(move |body| {
            if let InvokeResponseBody::Json(j) = body {
                s2.lock().unwrap().push(j);
            }
            Ok(())
        }));
        assert_eq!(snap.pending_deep_links, vec![link.clone()]);
        hub.deep_link(link);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].contains(r#""kind":"deepLink""#), "{}", seen[0]);
        assert!(
            hub.subscribe(Channel::new(|_| Ok(())))
                .pending_deep_links
                .is_empty()
        );
    }

    #[test]
    fn hub_pushes_menu_clicks_and_drops_them_without_a_listener() {
        let hub = AppEventHub::default();
        assert!(!hub.menu(MenuAction::Find), "no UI yet");
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        let snap = hub.subscribe(Channel::new(move |body| {
            if let InvokeResponseBody::Json(j) = body {
                s2.lock().unwrap().push(j);
            }
            Ok(())
        }));
        assert!(
            snap.pending_deep_links.is_empty(),
            "menu clicks are never queued"
        );
        assert!(hub.menu(MenuAction::AddGame));
        assert_eq!(
            *seen.lock().unwrap(),
            vec![r#"{"kind":"menu","action":"addGame"}"#.to_owned()]
        );
        hub.subscribe(Channel::new(|_| Err(tauri::Error::FailedToReceiveMessage)));
        assert!(!hub.menu(MenuAction::Settings), "a dead channel");
    }

    #[test]
    fn hub_pushes_the_quit_s_step_and_drops_it_without_a_listener() {
        let hub = AppEventHub::default();
        assert!(!hub.quitting(QuitStep::Steam), "no UI yet");
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        let snap = hub.subscribe(Channel::new(move |body| {
            if let InvokeResponseBody::Json(j) = body {
                s2.lock().unwrap().push(j);
            }
            Ok(())
        }));
        assert!(snap.pending_deep_links.is_empty(), "never queued");
        assert!(hub.quitting(QuitStep::Steam));
        assert_eq!(
            *seen.lock().unwrap(),
            vec![r#"{"kind":"quitting","step":"steam"}"#.to_owned()]
        );
    }

    #[test]
    fn hub_requeues_when_the_channel_is_dead_and_caps_the_queue() {
        let hub = AppEventHub::default();
        hub.subscribe(Channel::new(|_| Err(tauri::Error::FailedToReceiveMessage)));
        let link = parse_deep_link("wintomac://launch/steam:1").unwrap();
        for _ in 0..(MAX_PENDING + 5) {
            hub.deep_link(link.clone());
        }
        let snap = hub.subscribe(Channel::new(|_| Ok(())));
        assert_eq!(snap.pending_deep_links.len(), MAX_PENDING);
    }
}
