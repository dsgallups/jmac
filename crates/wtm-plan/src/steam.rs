//! Steam-aware planning (ARCHITECTURE §10.3 rule 1, §12.2 steps 8 and 10, §12.3; WP-3.9).
//!
//! - **Placement** ([`placement`]). A Steam title that needs the Windows client (Steamworks or
//!   SteamStub by its scan or its catalog DRM, or `runtime.needs_steam_client` set by a layer above
//!   `Global`) launches into the Steam prefix, on that prefix's lane (§10.3 rule 1). Everything
//!   else, local games with a `steam_api.dll` included (no app id, so no client launch), gets its
//!   own prefix (§12.2 step 8).
//! - **Steam needs** ([`steam_needs`]): for a launch into the Steam prefix only. The `ActiveUser`
//!   gate is always on (the client must be signed in before a Steamworks title starts, §7.4 step
//!   4), the launch mode is `steam.launch` (direct spawn by default; `-applaunch` per recipe or
//!   user), and Cloud follows the mode (§12.3): `via-api` for a direct spawn, `via-applaunch` for
//!   `-applaunch`.
//! - **A Steamworks title run without the client** ([`own_prefix_appid`]): it has no `SteamNeeds`,
//!   but keeps `SteamAppId`/`SteamGameId`, so `SteamAPI_RestartAppIfNecessary` leaves it alone.
//! - **Cloud for the game page** ([`cloud_policy`]): the same for a Steam-prefix title, and
//!   `not-synced` for a Steam title in its own prefix. `None` for games that are not Steam titles.
//! - **Reroute** ([`reroute_to_steam`]): after `Advance::RerouteToSteam` (a `SteamNotReady`
//!   outcome or a DRM signature in a game's own prefix, §7.6, §10.5) the next plan runs in the
//!   Steam prefix with `needs_steam_client = true` at the `Learned` layer, a fresh fallback cursor
//!   (a reroute is not a renderer attempt), and a `MigrateSaves { from, to }` job for the caller.
//!   A title a recipe or the user set to run without the client stays where it is.

use crate::Error;
use crate::route::is_steam_prefix;
use wtm_model::{
    CloudPolicy, Effective, FallbackCursor, InstalledPrefix, JobKind, LaunchPlan, Layer, Origin,
    PlanError, PlanInputs, PrefixId, SessionKind, SteamLaunch, SteamNeeds,
};

/// Where a game launch runs (§10.3 rule 1, §12.2 step 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// The shared Steam prefix, on its lane, with the client gate.
    SteamPrefix,
    /// The game's own prefix (`g-<slug>-<rt8>`, or the scratch prefix of `--exe`).
    OwnPrefix,
}

/// The origin of a `needs_steam_client` decided by the DRM the scan or the catalog found.
const DRM_ORIGIN: (&str, &str) = ("scan", "drm");

/// The origin `reroute_to_steam` gives the learned value: the same `learned#<key>` the core's
/// `Learned` overlay gives it on every later plan (M4 contracts C1, E9's key), so `game explain`
/// shows one origin before and after the reroute.
pub const LEARNED_ORIGIN: (&str, &str) = ("learned", "runtime.needs_steam_client");

/// Whether the game needs the Windows Steam client, with the layer that decided it: a value set
/// above `Global` (recipe, learned, user) wins in either direction (§10.4 precedence); otherwise
/// the DRM of the scan or of the game (Steamworks, SteamStub) decides.
pub fn needs_steam_client(inputs: &PlanInputs) -> Effective<bool> {
    let configured = &inputs.config.needs_steam_client;
    if configured.layer.rank() > Layer::Global.rank() {
        return configured.clone();
    }
    if drm_needs_client(inputs) {
        Effective::new(true, Layer::Global, Origin::new(DRM_ORIGIN.0, DRM_ORIGIN.1))
    } else {
        configured.clone()
    }
}

/// Whether the DRM of the game or of its scan is one the client serves (Steamworks, SteamStub).
fn drm_needs_client(inputs: &PlanInputs) -> bool {
    inputs
        .game
        .as_ref()
        .is_some_and(|g| g.drm.needs_steam_client())
        || inputs
            .scan
            .as_ref()
            .and_then(|s| s.drm.as_ref())
            .is_some_and(|d| d.needs_steam_client())
}

/// Where this game launches (see the module docs). Only a Steam title (one with an app id) can
/// launch into the Steam prefix.
pub fn placement(inputs: &PlanInputs) -> Placement {
    let steam_title = inputs
        .game
        .as_ref()
        .is_some_and(|g| g.steam_appid.is_some());
    let renders = matches!(inputs.kind, SessionKind::Game | SessionKind::Export(_));
    if renders && steam_title && needs_steam_client(inputs).value {
        Placement::SteamPrefix
    } else {
        Placement::OwnPrefix
    }
}

/// §12.3: how Cloud syncs for a launch into the Steam prefix in `launch` mode.
fn cloud_for(launch: SteamLaunch) -> CloudPolicy {
    match launch {
        SteamLaunch::Direct => CloudPolicy::ViaApi,
        SteamLaunch::Applaunch => CloudPolicy::ViaApplaunch,
    }
}

/// What a game launching into the Steam prefix needs (§12): `None` for any other launch, or when
/// the game does not need the client.
pub(crate) fn steam_needs(inputs: &PlanInputs, prefix: &InstalledPrefix) -> Option<SteamNeeds> {
    if !matches!(inputs.kind, SessionKind::Game) || !is_steam_prefix(&prefix.meta.role) {
        return None;
    }
    let appid = inputs.game.as_ref()?.steam_appid?;
    if !needs_steam_client(inputs).value {
        return None;
    }
    let launch = inputs.config.steam_launch.value;
    Some(SteamNeeds {
        appid,
        gate: true,
        launch,
        cloud: cloud_for(launch),
    })
}

/// The app id of a game launch outside the Steam prefix: a title that ships Steamworks but that a
/// layer above `Global` runs without the client (`needs_steam_client = false`). `None` for the
/// Steam prefix, whose launches take it from [`SteamNeeds`], and for titles without Steamworks,
/// where nothing reads it.
///
/// `SteamAPI_RestartAppIfNecessary` returns false at once when `SteamAppId` is set, or when
/// `steam_appid.txt` opens from the current directory (read from the code of Red Eclipse 2's
/// `steam_api64.dll`). Otherwise it asks Steam to start the title (`steam.exe` or
/// `steam://run/<appid>` through `ShellExecuteW`) and returns true when that call succeeds, and the
/// game then exits. The file does not help: the game may change directory first (Red Eclipse 2
/// climbs from `bin/amd64` to its root, where the file is not), and a game's folder is never
/// written. So the launch sets the variable, as Steam does for a game it starts.
pub(crate) fn own_prefix_appid(inputs: &PlanInputs) -> Option<u32> {
    let own = placement(inputs) == Placement::OwnPrefix;
    if !matches!(inputs.kind, SessionKind::Game) || !own || !drm_needs_client(inputs) {
        return None;
    }
    inputs.game.as_ref()?.steam_appid
}

/// How a Steam title's saves sync with Steam Cloud (§12.3), for the game page: through the
/// client in the Steam prefix (`via-api` direct, `via-applaunch` with `-applaunch`), never in a
/// game's own prefix (`not-synced`). `None` for games that are not Steam titles.
pub fn cloud_policy(inputs: &PlanInputs) -> Option<CloudPolicy> {
    inputs.game.as_ref()?.steam_appid?;
    Some(match placement(inputs) {
        Placement::SteamPrefix => cloud_for(inputs.config.steam_launch.value),
        Placement::OwnPrefix => CloudPolicy::NotSynced,
    })
}

/// The `needs_steam_client` value a reroute records: `true` at the `Learned` layer.
pub fn learned_needs_steam() -> Effective<bool> {
    Effective::new(
        true,
        Layer::Learned,
        Origin::new(LEARNED_ORIGIN.0, LEARNED_ORIGIN.1),
    )
}

/// The plan after a reroute to the Steam prefix, and what moves with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reroute {
    /// The inputs the plan was made from (the Steam prefix, the learned value, a fresh cursor),
    /// for `plan.json` and replay.
    pub inputs: PlanInputs,
    pub plan: LaunchPlan,
    /// The prefix the failed launch ran in (the saves' source).
    pub from: PrefixId,
    /// The Steam prefix.
    pub to: PrefixId,
}

impl Reroute {
    /// The job that copies the saves (§9.5 "Save migration", §7.6).
    pub fn migrate_saves(&self) -> JobKind {
        JobKind::MigrateSaves {
            from: self.from.clone(),
            to: self.to.clone(),
        }
    }
}

/// The reroute after `Advance::RerouteToSteam` (§7.6 "A game routed DRM-free needs Steam",
/// §10.5): `from` is the plan that ended `SteamNotReady` (or with a DRM signature) in the game's
/// own prefix; `inputs` are that launch's inputs; `steam` is the Steam prefix (`inputs.steam`
/// names it). The renderer chain does not advance: the cursor starts empty in the Steam prefix.
///
/// Refused when the game is not a Steam title (`NotASteamTitle`), when `from` already ran in the
/// Steam prefix or a layer above `Global` (a recipe, the user) sets `needs_steam_client = false`
/// (`RerouteRefused`), and when the Steam prefix is missing or is not the one `inputs.steam` names
/// (`PrefixMissing`). The `Learned` layer outranks a recipe for every other value; here that would
/// let one DRM line in a log undo what the recipe's author tested, and the title would need the
/// client for good. Such a launch carries `own_prefix_appid`'s `SteamAppId`, so the supervisor
/// expects its DRM lines (`wtm_supervisor::steam::runs_without_the_client`) and a run that plays on
/// is not `SteamNotReady`.
pub fn reroute_to_steam(
    inputs: &PlanInputs,
    from: &LaunchPlan,
    steam: &InstalledPrefix,
) -> Result<Reroute, Error> {
    let game = inputs.game.as_ref().ok_or(Error::GameMissing)?;
    if game.steam_appid.is_none() {
        return Err(Error::NotASteamTitle(game.id.clone()));
    }
    let view = inputs.steam.as_ref().ok_or(PlanError::PrefixMissing)?;
    if steam.meta.id != view.prefix || !is_steam_prefix(&steam.meta.role) {
        return Err(PlanError::PrefixMissing.into());
    }
    if from.prefix == view.prefix || from.steam.is_some() {
        return Err(Error::RerouteRefused(format!(
            "{} already ran in the Steam prefix {}",
            game.id, from.prefix
        )));
    }
    let configured = &inputs.config.needs_steam_client;
    if configured.layer.rank() > Layer::Global.rank() && !configured.value {
        return Err(Error::RerouteRefused(format!(
            "{} is set to run without the Steam client ({}#{})",
            game.id, configured.origin.file, configured.origin.key
        )));
    }
    let mut rerouted = inputs.clone();
    if configured.layer.rank() <= Layer::Learned.rank() {
        rerouted.config.needs_steam_client = learned_needs_steam();
    }
    rerouted.prefix = Some(steam.clone());
    rerouted.cursor = FallbackCursor::default();
    let plan = crate::plan(&rerouted)?;
    if plan.steam.is_none() {
        return Err(Error::RerouteRefused(format!(
            "{} does not launch as a game in the Steam prefix",
            game.id
        )));
    }
    Ok(Reroute {
        to: plan.prefix.clone(),
        from: from.prefix.clone(),
        inputs: rerouted,
        plan,
    })
}

/// Whether `id` is a Steam prefix id (`steam-local-<rt8>`, `steam-<acct8>-<rt8>`, §4).
pub(crate) fn is_steam_prefix_id(id: &PrefixId) -> bool {
    id.as_str().starts_with("steam-")
}
