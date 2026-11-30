//! Linux-only games (ARCHITECTURE §13) and Mac-native ones: the hand-off to the Mac app that
//! plays them (M4 WP-4.6 tasks 1–2; contracts C1, D2, D7, E6).
//!
//! Owner: WP-4.6 (Team Steam). Declared empty by WP-0.3.
//!
//! - [`handler_view`] (the library tile, `GameSummary.handler`): a Linux-only title is handed to
//!   steamac ("Open in steamac"), a Mac-native one to Valve's Steam for Mac ("Play in Steam"),
//!   each with whether that app is installed.
//! - [`external_hint`] (what `not_in_library` says to an owned title that does not run in Wine
//!   here): `wintomac steam open <appid>`.
//! - [`game_open_external`] (`steam open`, the tile's button): a Mac-native title opens
//!   `steam://run/<appid>` when native Steam has it installed, else `steam://install/<appid>`;
//!   a Linux-only one opens steamac by bundle id with no arguments (it takes no app id, research
//!   4.6-R), and the user starts the title from Steam in SteamOS. A missing handler opens its
//!   download page ("Install Steam for Mac", steamac's releases). Nothing is supervised.
//!
//! Detection and opening go through `wtm_linux::SteamacHandOff` over the compiled catalog's
//! `[handoff]` bundle ids (one process-wide instance, so its 10 s detection cache is shared). The
//! services' `LinuxRunner` seam (C7) is the same type in the product, but its trait cannot hand
//! off (no `hand_off`/`open_url`, and `launch` returns a supervised process), and
//! [`handler_view`]/[`external_hint`] are called with the data root only. So the seam's
//! **presence** decides: a core whose `Seams` carry a `LinuxRunner` (`CoreConfig::product`/`app`:
//! the CLI and the app) hands off through macOS; one without it (`CoreConfig::new`/`at`, the
//! product-core tests) sees a Mac with no handler and opens nothing (`wtm_linux::NoMacApps`).
//! Routing the hand-off through the trait itself is a contract request (contract-changes
//! "M4: WP-4.6", request 10).

use super::Services;
use crate::api::{HandOffAction, HandOffView, HandlerKind, HandlerView};
use std::path::Path;
use std::sync::LazyLock;
use wtm_linux::SteamacHandOff;
use wtm_model::{CoreError, GameId};
use wtm_steam::library::store::Classification;

fn catalog_handoff() -> Option<wtm_model::catalog::HandoffCatalog> {
    wtm_catalog::compiled()
        .ok()
        .and_then(|c| c.catalog().steam.handoff.clone())
}

/// The product's hand-off (macOS itself).
#[cfg_attr(test, allow(dead_code))]
static PRODUCT: LazyLock<SteamacHandOff> = LazyLock::new(|| SteamacHandOff::new(catalog_handoff()));

/// A test's Mac apps per data root. A test that names none sees an empty Mac (no handler
/// installed, nothing opened), so no test asks LaunchServices.
#[cfg(test)]
pub(crate) static TEST_APPS: LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, SteamacHandOff>>,
> = LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// A hand-off that sees no handler app and opens nothing.
fn no_apps() -> SteamacHandOff {
    SteamacHandOff::with_apps(catalog_handoff(), std::sync::Arc::new(wtm_linux::NoMacApps))
}

/// The hand-off for the data root `data`: macOS's own (unit tests: the scripted Mac a test named
/// for `data`, else none).
fn handoff(data: &Path) -> SteamacHandOff {
    #[cfg(test)]
    {
        let found = TEST_APPS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(data)
            .cloned();
        found.unwrap_or_else(no_apps)
    }
    #[cfg(not(test))]
    {
        let _ = data;
        PRODUCT.clone()
    }
}

/// The hand-off `steam open` uses in `s`: [`handoff`] when the core carries a `LinuxRunner` (the
/// product's), else one that opens nothing (module doc).
fn handoff_of(s: &Services) -> SteamacHandOff {
    if s.seams.linux_runner.is_some() || cfg!(test) {
        handoff(&s.root.data)
    } else {
        no_apps()
    }
}

/// Hands Mac-native or Linux-only title `id` to Valve's Steam or steamac (`open`, bounded), or
/// opens the handler's download page when it is missing (M4 contracts D7, E6). `InvalidInput`
/// for a non-Steam game, `Unsupported` for a title that plays in wintomac (Windows; cli.md and
/// `FakeCore` say the same), `NotFound`
/// while the library knows no platform for it. `launched` is false when macOS refused to open.
pub(crate) async fn game_open_external(s: &Services, id: GameId) -> Result<HandOffView, CoreError> {
    let appid = id.steam_appid().ok_or_else(|| {
        CoreError::invalid_input(format!(
            "{id} is not a Steam title: only Steam titles are handed to another app"
        ))
    })?;
    let data = s.root.data.clone();
    let native_has = super::steam::native_steam_has(s, appid);
    let h = handoff_of(s);
    tokio::task::spawn_blocking(move || open_external(&data, appid, native_has, &h))
        .await
        .map_err(|e| CoreError::internal(format!("hand-off task: {e}")))?
}

/// [`game_open_external`] once the title's class is known (blocking: files, LaunchServices,
/// `open`).
fn open_external(
    data: &Path,
    appid: u32,
    native_has: bool,
    h: &SteamacHandOff,
) -> Result<HandOffView, CoreError> {
    // A just-installed handler is seen at once.
    h.forget();
    let open = |url: &str| {
        h.open_url(url)
            .inspect_err(|e| tracing::warn!(appid, url, error = %e, "the hand-off did not open"))
            .is_ok()
    };
    match super::steam::titles::class_of(data, appid) {
        Classification::MacNative => {
            let handler = HandlerKind::NativeSteam;
            if h.native_steam().is_none() {
                return Ok(HandOffView {
                    handler,
                    action: HandOffAction::InstallHandler,
                    launched: open(wtm_linux::NATIVE_STEAM_PAGE),
                });
            }
            let (action, url) = if native_has {
                (HandOffAction::Run, wtm_linux::steam_run_url(appid))
            } else {
                (HandOffAction::Install, wtm_linux::steam_install_url(appid))
            };
            Ok(HandOffView {
                handler,
                action,
                launched: open(&url),
            })
        }
        Classification::LinuxOnly => {
            let handler = HandlerKind::Steamac;
            if h.steamac().is_none() {
                return Ok(HandOffView {
                    handler,
                    action: HandOffAction::InstallHandler,
                    launched: open(wtm_linux::STEAMAC_PAGE),
                });
            }
            let launched = h
                .hand_off()
                .inspect_err(|e| tracing::warn!(appid, error = %e, "steamac did not open"))
                .is_ok();
            Ok(HandOffView {
                handler,
                action: HandOffAction::Run,
                launched,
            })
        }
        Classification::Windows => Err(CoreError::unsupported(format!(
            "steam:{appid} plays in jmac (its Windows build): use Play"
        ))
        .with_detail(format!("`jmac run steam:{appid}`"))),
        Classification::Unknown => Err(CoreError::not_found(format!(
            "jmac does not know steam:{appid}'s platforms yet: refresh the Steam library"
        ))
        .with_detail("`jmac steam library --refresh`")),
    }
}

/// The hand-off of Steam title `appid` when it is Mac-native or Linux-only (the owned list's
/// classification), with whether its handler app is installed.
pub(crate) fn handler_view(
    data: &Path,
    _appid: u32,
    mac_native: bool,
    linux_only: bool,
) -> Option<HandlerView> {
    let h = || handoff(data);
    if linux_only {
        Some(HandlerView {
            kind: HandlerKind::Steamac,
            available: h().steamac().is_some(),
        })
    } else if mac_native {
        Some(HandlerView {
            kind: HandlerKind::NativeSteam,
            available: h().native_steam().is_some(),
        })
    } else {
        None
    }
}

/// What to say instead of "install it from the Steam page" for an owned title that does not run in
/// Wine here: `plain` for the message (the game's Open button, WP-4.5.2: no CLI command), `cli`
/// for the detail the CLI prints (`wintomac steam open <appid>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExternalHint {
    pub(crate) plain: String,
    pub(crate) cli: String,
}

/// [`ExternalHint`] for `appid`; `None` for any other title (today's message).
pub(crate) fn external_hint(data: &Path, appid: u32) -> Option<ExternalHint> {
    let cli = format!("`jmac steam open {appid}`");
    match super::steam::titles::class_of(data, appid) {
        Classification::MacNative => Some(ExternalHint {
            plain: "it has a Mac version, which plays in Steam for Mac: open it from its page \
                    (or choose the Windows version in its settings to play it here)"
                .into(),
            cli,
        }),
        Classification::LinuxOnly => Some(ExternalHint {
            plain: "it is Linux-only: open it in steamac from its page, then start it from \
                    Steam in SteamOS"
                .into(),
            cli,
        }),
        Classification::Windows | Classification::Unknown => None,
    }
}

#[cfg(test)]
mod tests;
