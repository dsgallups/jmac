//! Compat services: recipe lint and explain, and the resolver the launch services call
//! (ARCHITECTURE §14).
//!
//! Owner: WP-1.6 (Team Compat); M4's compat breadth is WP-4.3's (`compat/{hints,share,
//! winetricks}.rs`: the ProtonDB and anti-cheat hints, "Share this result", the winetricks stage).
//!
//! - `recipe lint [path]`: the bundled recipes (compiled in by `wtm-compat`'s `build.rs`), or the
//!   files under `path`, checked by `wtm_compat::lint` against the compiled-in catalog.
//! - `recipe explain <game-id>`: which recipe, engine profile and variants apply, from the
//!   library's scan when the game is in the library, else from its store id alone.
//! - [`resolve_for`], [`launch_config`] and [`user_overlay`]: what the library and session
//!   services use to build a launch's `EffectiveConfig` from the compiled recipes. Every plan of
//!   `services::library` starts from `launch_config`.
//! - [`catalog_drives`]: `defaults.drives`, the `Global` layer of `runtime.drives`, for both.
//! - **M4 commands** (contracts D4, D11; WP-4.3): [`protondb_hint`] (the side-car, and the live
//!   endpoint only while `Settings.protondb_online` is on; its base URL is a seam private to
//!   `compat::hints`), [`anticheat_hint`] and [`game_share_result`].
//! - **M4 seams** (contracts C1; the library service keeps the call sites): [`launch_config`]
//!   resolves with the stored user layer under the command line, the learned overlay and, on the
//!   second pass, the routed facts (so the `Lane` layer and `[[variant]] when.renderer|lane|
//!   runtime|api|macos` hold at launch), and keeps the [`Resolution`]; [`rating_for`] (the
//!   staleness badge, §14), [`anticheat_for`], [`flag_views`] and [`explain_values`] (E9's
//!   additive keys) feed the library's summary, page and "Why?"; [`overrides_get`]/
//!   [`overrides_set`] are the per-game user layer (`$DATA/games/<id>/overrides.toml`). Every seam
//!   is synchronous and takes `data`, because its callers run in `spawn_blocking` with only the
//!   data path.
//! - **The winetricks stage** ([`winetricks_stage`]): the one place allowlisted verbs run, and
//!   only those `catalog/winetricks.toml` marks `macos_tested` (`compat::winetricks`). Its two
//!   callers are Core's one-time edits in other WPs' files: the dependencies stage
//!   (`services::steam::manage`, the verbs `catalog/redists.toml` names for a title's
//!   redistributables) and the launch's prefix reconcile (`services::prefix::ensure_for_launch`,
//!   the plan's `winetricks`, from `EffectiveConfig.winetricks`). Each records what ran in
//!   `AppliedState.winetricks`.
//! - **Drafts** (U4): an imported protonfixes recipe is compiled in with `draft = true` and
//!   changes nothing: `RecipeDb::find` never returns it, so no seam here sees it, except "Share
//!   this result", whose row promotes it.

mod hints;
mod share;
mod winetricks;

use super::Services;
use crate::api::{
    AnticheatHintDto, AnticheatSupport, EnvPair, EnvPairView, ExplainedValue, FlagSeverity,
    FlagView, LintLevel, LintProblem, ProtonDbHint, RecipeExplainView, RecipeLintReport,
    ShareRunDto, ShareSnippetDto, StalenessView, UserOverridesDto, UserOverridesView,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use wtm_compat::{
    Facts, GameKey, Level, Overlay, RecipeDb, Resolution, ResolveInputs, Scope, SourceFile,
    Subject, UserLayer,
};
use wtm_model::{
    ApiProfile, CoreError, DrivePolicyPref, Effective, EffectiveConfig, ErrorKind, GameId, GfxApi,
    IssueFlag, Layer, Origin, Platform, Rating, RendererId, SteamLaunch, SyncMode,
};

/// The user layer's file for what the command line passes (`--renderer`, `-- <args>`), as
/// `services::library` names it.
const COMMAND_LINE: &str = "command line";

/// The directories of a `recipes/` root whose name gives a file its kind.
const KIND_DIRS: [&str; 3] = ["engines", "steam", "other"];

/// The ProtonDB hint of Steam title `appid` (D4, D11): the live summary (cached 7 days, ≤ 1
/// request/s) while `Settings.protondb_online` is on, else, or when it knows nothing, the newest
/// `compat/protondb-<yyyymm>.json` side-car; `None` when neither knows the app. A
/// "Linux/Proton hint" only: it never changes a launch.
pub(crate) async fn protondb_hint(
    s: &Services,
    appid: u32,
) -> Result<Option<ProtonDbHint>, CoreError> {
    let online = super::system::settings_get(s).await?.protondb_online;
    let fetch = if online { Some(hints::http()?) } else { None };
    let data = s.root.data.clone();
    let now = hints::now_secs();
    let h = hints::protondb_hint(&data, appid, fetch.as_deref(), now).await?;
    if let Some(found) = h.clone() {
        let _ = tokio::task::spawn_blocking(move || {
            hints::index(&data, appid, Some(&found), None, now);
        })
        .await;
    }
    Ok(h)
}

/// The anti-cheat hint of Steam title `appid` (M4 contracts D4): the AreWeAntiCheatYet side-car
/// in `$DATA/compat` (`unknown` when it lists no entry), `None` without a side-car.
pub(crate) async fn anticheat_hint(
    s: &Services,
    appid: u32,
) -> Result<Option<AnticheatHintDto>, CoreError> {
    if appid == 0 {
        return Err(CoreError::invalid_input("A Steam appid is never 0."));
    }
    let data = s.root.data.clone();
    tokio::task::spawn_blocking(move || {
        let h = hints::anticheat_hint(&data, appid)?;
        if let Some(found) = &h {
            hints::index(&data, appid, None, Some(found), hints::now_secs());
        }
        Ok(h)
    })
    .await
    .map_err(|e| CoreError::internal(format!("compat task: {e}")))?
}

/// "Share this result" (M4 contracts D4, E10): the `[[tested]]` row of the run the user rated, as
/// a snippet that lints clean (`compat::share`).
pub(crate) async fn game_share_result(
    s: &Services,
    id: GameId,
    run: ShareRunDto,
) -> Result<ShareSnippetDto, CoreError> {
    share::share_result(s, id, run).await
}

/// The compiled-in recipe set.
pub(crate) fn recipes() -> Result<&'static RecipeDb, CoreError> {
    wtm_compat::compiled().map_err(|e| CoreError::integrity(e.to_string()))
}

pub(crate) async fn recipe_lint(
    _s: &Services,
    path: Option<String>,
) -> Result<RecipeLintReport, CoreError> {
    let catalog = wtm_catalog::compiled()?;
    let (files, scope) = match path {
        None => (wtm_compat::compiled_sources(), Scope::Root),
        Some(p) => tokio::task::spawn_blocking(move || read_sources(Path::new(&p)))
            .await
            .map_err(|e| CoreError::internal(format!("recipe lint task: {e}")))??,
    };
    let report = wtm_compat::lint(&files, Some(catalog.catalog()), scope);
    Ok(RecipeLintReport {
        files: report.files,
        problems: report
            .problems
            .into_iter()
            .map(|p| LintProblem {
                file: p.file,
                level: match p.level {
                    Level::Error => LintLevel::Error,
                    Level::Warning => LintLevel::Warning,
                },
                message: p.message,
            })
            .collect(),
    })
}

/// The recipe files under `path` (a `recipes/` root, one of its `engines/`, `steam/` or `other/`
/// directories, or one file), each named for problems by its own path. A non-UTF-8 file is read
/// lossily, so it fails to parse with a message rather than failing the whole run.
fn read_sources(path: &Path) -> Result<(Vec<SourceFile>, Scope), CoreError> {
    let meta = std::fs::metadata(path).map_err(|e| {
        CoreError::new(
            if e.kind() == std::io::ErrorKind::NotFound {
                ErrorKind::NotFound
            } else {
                ErrorKind::InvalidInput
            },
            format!("Cannot read {}: {e}", path.display()),
        )
    })?;
    let name = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let kind_dir = |p: &Path| Some(name(p)).filter(|n| KIND_DIRS.contains(&n.as_str()));
    if meta.is_file() {
        let rel = match path.parent().and_then(kind_dir) {
            Some(dir) => format!("{dir}/{}", name(path)),
            None => name(path),
        };
        return Ok((vec![source(path, rel)?], Scope::Part));
    }
    let (prefix, scope) = match kind_dir(path) {
        Some(dir) => (format!("{dir}/"), Scope::Part),
        None => (String::new(), Scope::Root),
    };
    let mut found = Vec::new();
    walk(path, &mut found)?;
    found.sort();
    let mut files = Vec::new();
    for f in found {
        let below = f
            .strip_prefix(path)
            .map_err(|e| CoreError::internal(e.to_string()))?
            .to_string_lossy()
            .into_owned();
        let rel = format!("{prefix}{below}");
        if scope == Scope::Root && wtm_compat::recipe::OTHER_ENTRIES.contains(&rel.as_str()) {
            continue;
        }
        files.push(source(&f, rel)?);
    }
    Ok((files, scope))
}

fn source(path: &Path, rel: String) -> Result<SourceFile, CoreError> {
    let bytes = std::fs::read(path)
        .map_err(|e| CoreError::invalid_input(format!("Cannot read {}: {e}", path.display())))?;
    Ok(SourceFile {
        rel,
        display: path.display().to_string(),
        text: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

/// Every file below `dir`, dot files aside.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), CoreError> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| CoreError::invalid_input(format!("Cannot read {}: {e}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| CoreError::invalid_input(e.to_string()))?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let p = entry.path();
        if p.is_dir() {
            walk(&p, out)?;
        } else {
            out.push(p);
        }
    }
    Ok(())
}

pub(crate) async fn recipe_explain(
    s: &Services,
    id: GameId,
) -> Result<RecipeExplainView, CoreError> {
    let db = recipes()?;
    // The library's scan gives the engine and bitness; without the game in the library (or
    // before the library service lands) a store id still finds its recipe.
    let scan = match super::library::game_get(s, id.clone()).await {
        Ok(detail) => detail.scan.map(|v| ApiProfile {
            apis: v.api.into_iter().collect(),
            bitness: v.bitness,
            engine: v.engine,
            ..ApiProfile::default()
        }),
        Err(e)
            if crate::is_not_implemented(&e)
                || (e.kind == ErrorKind::NotFound && id.store() != "local") =>
        {
            None
        }
        Err(e) => return Err(e),
    };
    let key = GameKey::of_id(&id);
    let r = wtm_compat::resolve_explained(&ResolveInputs {
        db,
        subject: Subject::Key(&key),
        facts: Facts {
            scan,
            ..Facts::default()
        },
        learned: None,
        user: None,
    });
    Ok(explain_view(id, r))
}

fn explain_view(game: GameId, r: Resolution) -> RecipeExplainView {
    RecipeExplainView {
        game,
        recipe: r.recipe.as_ref().map(|x| x.id.clone()),
        rev: r.recipe.as_ref().map(|x| x.rev.to_string()),
        variants: r.variants,
        engine: r.engine,
        rating: r.rating,
        flags: r.config.known_issues,
        layers: r.layers,
    }
}

/// The resolved configuration of a launch from the compiled recipes: the entry point into
/// `wtm_compat::resolve`.
pub(crate) fn resolve_for(
    subject: Subject<'_>,
    facts: Facts,
    user: Option<&UserLayer>,
) -> Result<Resolution, CoreError> {
    resolve_with(subject, facts, None, user)
}

/// [`resolve_for`] with the learned slot (`ResolveInputs.learned`, WP-4.1's overlay).
fn resolve_with(
    subject: Subject<'_>,
    facts: Facts,
    learned: Option<&Overlay>,
    user: Option<&UserLayer>,
) -> Result<Resolution, CoreError> {
    Ok(resolve_in(recipes()?, subject, facts, learned, user))
}

/// [`resolve_with`] over a given recipe set (tests use their own).
fn resolve_in(
    db: &RecipeDb,
    subject: Subject<'_>,
    facts: Facts,
    learned: Option<&Overlay>,
    user: Option<&UserLayer>,
) -> Resolution {
    wtm_compat::resolve_explained(&ResolveInputs {
        db,
        subject,
        facts,
        learned,
        user,
    })
}

/// The compiled recipes' `runtime.needs_steam_client` for a game id, when a layer above `Global`
/// sets it (the rule of `wtm_plan::needs_steam_client`: such a value wins over the scan's DRM);
/// `None` when no recipe sets it. Red Eclipse 2's recipe sets `false` over its Steamworks.
pub(crate) fn recipe_needs_steam_client(id: &GameId) -> Option<bool> {
    let key = GameKey::of_id(id);
    let r = resolve_for(Subject::Key(&key), Facts::default(), None).ok()?;
    let v = &r.config.needs_steam_client;
    (v.layer.rank() > Layer::Global.rank()).then_some(v.value)
}

/// `defaults.drives` in `catalog/runtimes.toml` over a config's `runtime.drives` (ARCHITECTURE
/// §9.4, §23: the one flag that flips every game prefix): it replaces the `Global` value, so a
/// recipe or user layer that set the key keeps it. The usual `scoped` equals the built-in value
/// and changes nothing, so a plan and its hash stay as they were until the flag flips.
pub(crate) fn catalog_drives(c: &mut EffectiveConfig, flag: DrivePolicyPref) {
    if c.drives.layer == Layer::Global && c.drives.value != flag {
        c.drives = Effective::new(
            flag,
            Layer::Global,
            Origin::new("catalog/runtimes.toml", "defaults.drives"),
        );
    }
}

/// The compiled-in catalog's [`catalog_drives`].
pub(crate) fn with_catalog_drives(mut c: EffectiveConfig) -> Result<EffectiveConfig, CoreError> {
    let flag = wtm_catalog::compiled()?.catalog().runtimes.defaults.drives;
    catalog_drives(&mut c, flag);
    Ok(c)
}

/// What [`launch_config`] resolves: the effective config of one launch and the resolution it came
/// from (the recipe and its rating, for [`rating_for`]; `Planned` keeps it).
#[derive(Debug, Clone)]
pub(crate) struct LaunchConfig {
    pub(crate) config: EffectiveConfig,
    pub(crate) resolution: Resolution,
}

/// The `EffectiveConfig` of one launch of `subject` (a library game: `Subject::Game`, matched by
/// store id, entry exe and build; `Subject::Key` for a key alone), from the compiled recipes over
/// the scan's engine and bitness. The `User` layer is the game's stored overrides
/// (`$DATA/games/<id>/overrides.toml`, [`overrides_set`]) with what the command line passes over
/// them (file `command line`, or `command line + games/<id>/overrides.toml` when both set
/// something):
/// - `--renderer` becomes the chain of every scanned API (origin `graphics.<api>`);
/// - `-- <args>` follow the launch arguments below it (the recipe's, or the stored layer's), as
///   §16.5 says ("extra launch arguments after the recipe's"); a forbidden argument
///   (`-cef-enable-debugging`) is refused.
///
/// `learned` is the `Learned` layer's overlay (WP-4.1) and goes into `ResolveInputs.learned`.
/// `facts` are the second pass's routed facts (lane, renderer, API, macOS; M4 contracts C1), so
/// the `Lane` layer and `[[variant]]`s on `when.renderer`, `lane`, `runtime`, `api` and `macos`
/// hold at launch; the first pass has none.
#[allow(clippy::too_many_arguments)]
pub(crate) fn launch_config(
    data: &Path,
    subject: Subject<'_>,
    scan: &ApiProfile,
    renderer: Option<&RendererId>,
    args: &[String],
    learned: Option<&Overlay>,
    facts: Option<&Facts>,
) -> Result<LaunchConfig, CoreError> {
    launch_config_in(
        recipes()?,
        data,
        subject,
        scan,
        renderer,
        args,
        learned,
        facts,
    )
}

/// [`launch_config`] over a given recipe set (tests use their own).
#[allow(clippy::too_many_arguments)]
fn launch_config_in(
    db: &RecipeDb,
    data: &Path,
    subject: Subject<'_>,
    scan: &ApiProfile,
    renderer: Option<&RendererId>,
    args: &[String],
    learned: Option<&Overlay>,
    facts: Option<&Facts>,
) -> Result<LaunchConfig, CoreError> {
    if let Some(bad) = args
        .iter()
        .find(|a| wtm_compat::vocab::FORBIDDEN_ARGS.contains(&a.as_str()))
    {
        return Err(CoreError::invalid_input(format!(
            "`{bad}` is never passed to a game or the Steam client."
        )));
    }
    let mut facts = facts.cloned().unwrap_or_default();
    facts.scan = Some(scan.clone());
    let apis: Vec<GfxApi> = scan.apis.iter().copied().collect();
    let stored = match subject {
        Subject::Game(g) => match read_overrides(data, &g.id)? {
            Some(o) => {
                let dto = o.into_dto();
                Some(stored_overlay(&g.id, &dto, &apis)).filter(|o| !o.is_empty())
            }
            None => None,
        },
        _ => None,
    };
    let stored_file = match subject {
        Subject::Game(g) => overrides_file_label(&g.id),
        _ => String::new(),
    };
    let stored_layer = stored.clone().map(|overlay| UserLayer {
        file: stored_file.clone(),
        overlay,
    });
    let base = resolve_in(db, subject, facts.clone(), learned, stored_layer.as_ref());
    if renderer.is_none() && args.is_empty() {
        return Ok(LaunchConfig {
            config: with_catalog_drives(base.config.clone())?,
            resolution: base,
        });
    }
    let mut overlay = stored.clone().unwrap_or_default();
    if let Some(r) = renderer {
        for api in &scan.apis {
            overlay.chains.insert(*api, vec![r.clone()]);
        }
    }
    if !args.is_empty() {
        let mut all = base.config.launch.value.args.clone();
        all.extend(args.iter().cloned());
        overlay.args = Some(all);
    }
    let user = UserLayer {
        file: if stored.is_some() {
            format!("{COMMAND_LINE} + {stored_file}")
        } else {
            COMMAND_LINE.into()
        },
        overlay,
    };
    let resolution = resolve_in(db, subject, facts, learned, Some(&user));
    Ok(LaunchConfig {
        config: with_catalog_drives(resolution.config.clone())?,
        resolution,
    })
}

/// A library tile's rating and staleness badge (M4 contracts C1, D2/D3; §14 "Staleness"): the
/// recipe's `[[tested]]` rows against the plan's lane build (its runtime), renderer and macOS
/// major (`wtm_compat::staleness`). With a matching row the rating is that row's and there is no
/// badge; with rows for other builds only the rating is the recipe's and the badge reads
/// "Untested on this build" (`GameSummary.stale`); without rows, or without the routed facts to
/// compare, the recipe's rating and no badge. A learned failure (WP-4.1's store, not read yet)
/// will demote the shown rating one step.
pub(crate) fn rating_for(
    _data: &Path,
    resolution: &Resolution,
    facts: &Facts,
) -> (Rating, Option<StalenessView>) {
    let Ok(db) = recipes() else {
        return (resolution.rating, None);
    };
    let recipe = resolution.recipe.as_ref().and_then(|r| db.recipe(&r.id));
    let (Some(lane), Some(renderer), Some(macos)) = (&facts.lane, &facts.renderer, facts.macos)
    else {
        return (resolution.rating, None);
    };
    let st = wtm_compat::staleness::staleness(recipe, &lane.runtime, renderer, macos, false);
    match st.badge {
        wtm_compat::staleness::Badge::UntestedOnThisBuild => (
            st.rating,
            Some(StalenessView {
                badge: st.badge.key().to_owned(),
                label: st.badge.label().to_owned(),
                tested_on: st.latest.as_ref().map(|t| {
                    format!(
                        "{} · {} · macOS {} ({})",
                        t.wine, t.backend, t.macos, t.date
                    )
                }),
            }),
        ),
        _ => (st.rating, None),
    }
}

/// Writes `game`'s `compat_matches` row (`0050_compat.sql`; MILESTONES WP-4.3 task 8): its
/// recipe, engine, variants, rating and flags from a plan's resolution, whether a `[[tested]]` row
/// covers the plan's routed lane build, renderer and macOS major, stamped with
/// `wtm_compat::compiled_digest()` so a row of another recipe set reads as stale. An index only:
/// nothing is written on a root without `state.sqlite`. The library's `games_list`
/// (`services/library.rs`, WP-4.1's file) is asked to call it once per listed game (contract-changes
/// "M4: WP-4.3"); [`rating_for`] does not need it.
#[allow(dead_code)] // called by `games_list` once WP-4.1 wires it (contract-changes "M4: WP-4.3")
pub(crate) fn index_match(
    data: &Path,
    game: &wtm_model::GameView,
    resolution: &Resolution,
    facts: &Facts,
) -> Result<(), CoreError> {
    let paths = wtm_store::Paths::custom(data);
    if !paths.state_db().is_file() {
        return Ok(());
    }
    let tested_on_build = match (&facts.lane, &facts.renderer, facts.macos) {
        (Some(l), Some(r), Some(m)) => {
            wtm_compat::tested_row(&resolution.config.tested, &l.runtime, r, m).is_some()
        }
        _ => false,
    };
    let row = wtm_store::compat_rows::CompatMatchRow {
        game: game.id.clone(),
        fingerprint: GameKey::of_game(game).fingerprint,
        recipe_id: resolution.recipe.as_ref().map(|r| r.id.clone()),
        recipe_rev: resolution.recipe.as_ref().map(|r| r.rev),
        engine: resolution.engine.clone(),
        variants: resolution.variants.clone(),
        rating: resolution.rating,
        flags: resolution.config.known_issues.clone(),
        tested_on_build,
        recipes_digest: wtm_compat::compiled_digest().to_owned(),
        resolved_at: i64::try_from(hints::now_secs()).unwrap_or(i64::MAX),
    };
    let db = wtm_store::StateDb::open(&paths.state_db())?;
    Ok(db.compat_match_put(&row)?)
}

/// Whether Steam title `appid`'s anti-cheat works under Wine (M4 contracts C1, D2): the
/// AreWeAntiCheatYet side-car's verdict for a title it lists, else none.
pub(crate) fn anticheat_for(data: &Path, appid: u32) -> Option<AnticheatSupport> {
    hints::anticheat_support(data, appid)
}

/// The game page's known-issue flags with severity and explanation (M4 contracts C1, D3;
/// `wtm_compat::flags`): the config's flags (its recipe's) and the scan's (a launcher, an
/// anti-cheat, an installer no catalog entry covers), each once, blocking ones first. The
/// anti-cheat side-car's flags reach the page through `anticheat_hint` (this seam has no appid).
pub(crate) fn flag_views(
    _data: &Path,
    config: &EffectiveConfig,
    scan: &ApiProfile,
) -> Vec<FlagView> {
    let launchers = wtm_catalog::compiled()
        .map(|c| c.catalog().launchers.launchers.clone())
        .unwrap_or_default();
    let recipe: Vec<String> = config
        .known_issues
        .iter()
        .map(ToString::to_string)
        .collect();
    wtm_compat::flags::collect(&recipe, Some(scan), &[], &launchers)
        .into_iter()
        .filter_map(|v| {
            Some(FlagView {
                flag: IssueFlag::new(v.flag.as_str()).ok()?,
                severity: match v.severity {
                    wtm_compat::flags::Severity::Blocks => FlagSeverity::Blocks,
                    wtm_compat::flags::Severity::Warns => FlagSeverity::Warns,
                    wtm_compat::flags::Severity::Info => FlagSeverity::Info,
                },
                label: v.label,
                explanation: v.explanation,
                source: v.source.key().to_owned(),
            })
        })
        .collect()
}

/// Whether `key` is one of E9's additive value keys (printed when a layer sets it).
fn additive(key: &str, value: &str, layer: &Layer) -> bool {
    let per_api = key
        .strip_prefix("graphics.")
        .is_some_and(|a| GfxApi::ALL.iter().any(|x| x.as_str() == a));
    match key {
        "runtime.pin" | "graphics.vendor_override" => value != "none",
        "winetricks.verbs" => !value.is_empty(),
        "launch.working_dir" => true,
        // A recipe's (or a variant's, the learned or the user layer's) chain; the engine
        // profiles' chains are the selection table's business and stay out of the list.
        _ if per_api => layer.rank() > Layer::Engine(String::new()).rank(),
        _ => ["registry.", "file_edit.", "launch.replace_exe."]
            .iter()
            .any(|p| key.starts_with(p)),
    }
}

/// The value keys of `game explain` and `plan` (M4 contracts C1, E9). `planned` is the library's
/// list: the planner's decisions and the config-backed values under the recipe file's own keys
/// (Wave 0 renamed them). This adds E9's additive keys from `wtm_compat::explain::values`, each
/// only when a layer sets it (`runtime.pin`, `graphics.<api>`, `graphics.vendor_override`,
/// `registry.…`, `file_edit.…`, `winetricks.verbs`, `launch.replace_exe.…`,
/// `launch.working_dir`), before the known-issue and learned rows; a key the list already has is
/// left as it is.
pub(crate) fn explain_values(
    _data: &Path,
    config: &EffectiveConfig,
    planned: Vec<ExplainedValue>,
) -> Vec<ExplainedValue> {
    let extra: Vec<ExplainedValue> = wtm_compat::explain::values(config)
        .into_iter()
        .filter(|r| additive(&r.key, &r.value, &r.layer))
        .filter(|r| !planned.iter().any(|p| p.key == r.key))
        .map(|r| ExplainedValue {
            key: r.key,
            value: r.value,
            layer: r.layer,
            origin: r.origin,
        })
        .collect();
    if extra.is_empty() {
        return planned;
    }
    let at = planned
        .iter()
        .position(|v| v.key.starts_with("known_issue[") || v.key.starts_with("learned."))
        .unwrap_or(planned.len());
    let mut out = planned;
    out.splice(at..at, extra);
    out
}

/// The schema of `$DATA/games/<id>/overrides.toml`.
const OVERRIDES_SCHEMA: u32 = 1;

/// `$DATA/games/<id>/overrides.toml` (§5): the per-game user layer as `game_overrides_set` wrote
/// it, the whole layer at once. Field names are the DTO's in snake case; every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OverridesFile {
    schema: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chain: Option<Vec<RendererId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sync: Option<SyncMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    steam_launch: Option<SteamLaunch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retina: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    experimental: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_fps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metalfx: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hud: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    option_is_alt: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command_is_ctrl: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cursor_clipping: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dxr: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    d3dmetal_mtl4: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launch_variant: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<Platform>,
    /// `[[env]]` tables (last: TOML puts tables after plain keys).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    env: Option<Vec<EnvEntry>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvEntry {
    key: String,
    value: String,
}

impl OverridesFile {
    fn of(o: &UserOverridesDto) -> OverridesFile {
        OverridesFile {
            schema: OVERRIDES_SCHEMA,
            chain: o.chain.clone(),
            sync: o.sync,
            steam_launch: o.steam_launch,
            args: o.args.clone(),
            retina: o.retina,
            experimental: o.experimental,
            max_fps: o.max_fps,
            metalfx: o.metalfx,
            hud: o.hud,
            option_is_alt: o.option_is_alt,
            command_is_ctrl: o.command_is_ctrl,
            cursor_clipping: o.cursor_clipping,
            dxr: o.dxr,
            d3dmetal_mtl4: o.d3dmetal_mtl4,
            launch_variant: o.launch_variant,
            source: o.source,
            env: o.env.as_ref().map(|v| {
                v.iter()
                    .map(|p| EnvEntry {
                        key: p.key.clone(),
                        value: p.value.clone(),
                    })
                    .collect()
            }),
        }
    }

    fn into_dto(self) -> UserOverridesDto {
        UserOverridesDto {
            chain: self.chain,
            sync: self.sync,
            steam_launch: self.steam_launch,
            args: self.args,
            env: self.env.map(|v| {
                v.into_iter()
                    .map(|e| EnvPair {
                        key: e.key,
                        value: e.value,
                    })
                    .collect()
            }),
            retina: self.retina,
            experimental: self.experimental,
            max_fps: self.max_fps,
            metalfx: self.metalfx,
            hud: self.hud,
            option_is_alt: self.option_is_alt,
            command_is_ctrl: self.command_is_ctrl,
            cursor_clipping: self.cursor_clipping,
            dxr: self.dxr,
            d3dmetal_mtl4: self.d3dmetal_mtl4,
            launch_variant: self.launch_variant,
            source: self.source,
        }
    }

    fn view(&self) -> UserOverridesView {
        let mut v = UserOverridesView::from(&self.clone().into_dto());
        v.env = self.env.as_ref().map(|e| {
            e.iter()
                .map(|p| EnvPairView {
                    key: p.key.clone(),
                    value: p.value.clone(),
                })
                .collect()
        });
        v
    }
}

/// The overrides file of `id` as "Why?" names it (`games/steam-588430/overrides.toml`).
fn overrides_file_label(id: &GameId) -> String {
    let p = wtm_store::Paths::custom(Path::new("/")).game_overrides(id);
    p.strip_prefix("/")
        .map(|r| r.display().to_string())
        .unwrap_or_else(|_| p.display().to_string())
}

/// Reads the stored layer of `id`: `None` without a file; a file that cannot be read or parsed,
/// or of another schema, is an error (never "no overrides").
fn read_overrides(data: &Path, id: &GameId) -> Result<Option<OverridesFile>, CoreError> {
    let path = wtm_store::Paths::custom(data).game_overrides(id);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(CoreError::integrity(format!(
                "Cannot read {}: {e}",
                path.display()
            )));
        }
    };
    let f: OverridesFile = toml::from_str(&text)
        .map_err(|e| CoreError::integrity(format!("{} is damaged: {e}", path.display())))?;
    if f.schema != OVERRIDES_SCHEMA {
        return Err(CoreError::integrity(format!(
            "{} has schema {} (this build reads {OVERRIDES_SCHEMA})",
            path.display(),
            f.schema
        )));
    }
    Ok(Some(f))
}

/// The stored user layer of game `id` (`$DATA/games/<id>/overrides.toml`; M4 contracts C1, D1):
/// what `game_overrides_get` shows, and what the library reads for `launch_variant` and WP-4.6
/// for `source`. `Ok(None)` when nothing is stored; a file that cannot be read or parsed is an
/// error, never "no overrides", so the UI never sends an empty layer back over a damaged one.
pub(crate) fn overrides_get(
    data: &Path,
    id: &GameId,
) -> Result<Option<UserOverridesView>, CoreError> {
    Ok(read_overrides(data, id)?.map(|f| f.view()))
}

/// Replaces the stored user layer of game `id` with `o` (`game_overrides_set`; the whole layer,
/// so there is no "unset" value). It is checked as a layer first ([`user_overlay`]: reserved
/// variables, forbidden arguments, renderers the catalog lacks, a frame cap above 1000), then
/// written atomically; an all-`None` layer removes the file.
pub(crate) fn overrides_set(
    data: &Path,
    id: &GameId,
    o: &UserOverridesDto,
) -> Result<(), CoreError> {
    user_overlay(o, &[])?;
    let path = wtm_store::Paths::custom(data).game_overrides(id);
    let file = OverridesFile::of(o);
    if file
        == (OverridesFile {
            schema: OVERRIDES_SCHEMA,
            ..OverridesFile::default()
        })
    {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(CoreError::internal(format!(
                "Cannot remove {}: {e}",
                path.display()
            ))),
        };
    }
    let text = toml::to_string(&file)
        .map_err(|e| CoreError::internal(format!("overrides as TOML: {e}")))?;
    write_atomic(
        &path,
        &format!("# The user layer of {id} (jmac writes this file).\n{text}"),
    )
    .map_err(|e| CoreError::internal(format!("Cannot write {}: {e}", path.display())))
}

/// Writes `text` to `path` whole or not at all: a temp file of its own beside it (named by
/// process, a per-process counter and the time, created new, synced), then a rename. Concurrent
/// writers never share a temp file, and a reader sees the old file or the new one, never a part.
pub(super) fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("a file without a directory"))?;
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = dir.join(format!(
        ".{name}.{}.{}.{nanos}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Runs the allowlisted, macOS-tested winetricks `verbs` in `prefix` (§9.5, §12.2 step 6;
/// `compat::winetricks`): installs the pinned script when it is missing and pre-fetches each
/// verb's pinned payloads into `W_CACHE` through `wtm-fetch`, makes sure no server serves the
/// prefix (an idle one is waited out or stopped; a prefix in use leaves the verbs pending), takes
/// a snapshot, runs `WineTool::Winetricks` through `exec` with `handle` and a deadline, and
/// re-checks (a failed run rolls the prefix back and fails). Returns the verbs that ran (none
/// while they are pending), which the caller adds to `AppliedState.winetricks`; the caller passes
/// only verbs that set lacks, and holds the prefix as its own stage does (`ensure_for_launch`
/// holds the prefix lock; the dependencies stage runs it right after the redistributables, whose
/// checks leave the prefix's server lingering). A verb that is not macOS-tested is skipped
/// (logged); with today's catalog only `vcrun2010` (kickoff Q5) runs.
pub(crate) async fn winetricks_stage(
    s: &Services,
    exec: &dyn wtm_model::PrefixProcesses,
    prefix: &wtm_model::InstalledPrefix,
    handle: &wtm_model::PrefixHandle,
    verbs: &std::collections::BTreeSet<String>,
    cx: &wtm_model::JobCx,
) -> Result<std::collections::BTreeSet<String>, CoreError> {
    let cat = wtm_catalog::compiled()?;
    winetricks_stage_in(s, cat.catalog(), exec, prefix, handle, verbs, cx).await
}

/// [`winetricks_stage`] with `catalog` in place of the compiled one: the launch's prefix step
/// passes the compiled catalog it already holds, and the real-Wine harness of kickoff Q5
/// (`Core::winetricks_with_catalog`) one where the verb it settles is marked macOS-tested in
/// memory (contract-changes "M4: WP-4.3" §7 Core 3).
pub(crate) async fn winetricks_stage_in(
    s: &Services,
    catalog: &wtm_model::catalog::Catalog,
    exec: &dyn wtm_model::PrefixProcesses,
    prefix: &wtm_model::InstalledPrefix,
    handle: &wtm_model::PrefixHandle,
    verbs: &std::collections::BTreeSet<String>,
    cx: &wtm_model::JobCx,
) -> Result<std::collections::BTreeSet<String>, CoreError> {
    let paths = super::artifacts::paths(s);
    winetricks::stage(
        &s.root.data,
        catalog,
        move || super::artifacts::open_store_at(paths),
        exec,
        s.seams.winetricks_unwired.as_ref(),
        prefix,
        handle,
        verbs,
        cx,
    )
    .await
}

/// The user layer of one game from the "Why?" sheet's overrides (`game_overrides_set`, §16.3;
/// M4 contracts D1): the chain order goes to each of `apis` (the scanned APIs). Refuses what no
/// layer may set (`WINEPREFIX`, `DYLD_*`, …), as recipes do, a renderer the catalog lacks (or a
/// Vulkan driver), and a frame cap above 1000. `launch_variant` and `source` are not settings:
/// the library and WP-4.6 read them through [`overrides_get`].
pub(crate) fn user_overlay(o: &UserOverridesDto, apis: &[GfxApi]) -> Result<Overlay, CoreError> {
    let (out, refused) = overlay_of(o, apis);
    match refused.into_iter().next() {
        Some(why) => Err(CoreError::invalid_input(why)),
        None => Ok(out),
    }
}

/// The stored user layer of game `id` for a plan: what [`user_overlay`] would take, with each
/// entry it would refuse dropped and logged. The file was checked when it was written, so a
/// refusal here means this build's catalog or vocabulary moved since (a renderer renamed by a
/// version bump, a variable reserved later): the rest of the layer still applies, and the game
/// still plans (a dropped renderer leaves the selection table's order), instead of every plan of
/// the game failing over one stale entry. The "Why?" sheet still shows the stored file
/// ([`overrides_get`] reads it as it is), and saving it again checks it in full.
fn stored_overlay(id: &GameId, o: &UserOverridesDto, apis: &[GfxApi]) -> Overlay {
    let (out, refused) = overlay_of(o, apis);
    for why in refused {
        tracing::warn!(game = %id, "stored overrides: {why} Left out of this plan.");
    }
    out
}

/// The overlay of `o`, and why each entry left out of it was refused (none: the whole layer).
fn overlay_of(o: &UserOverridesDto, apis: &[GfxApi]) -> (Overlay, Vec<String>) {
    let mut refused = Vec::new();
    let mut out = Overlay {
        sync: o.sync,
        steam_launch: o.steam_launch,
        retina: o.retina,
        experimental_ok: o.experimental,
        metalfx: o.metalfx,
        hud: o.hud,
        option_is_alt: o.option_is_alt,
        command_is_ctrl: o.command_is_ctrl,
        cursor_clipping: o.cursor_clipping,
        ..Overlay::default()
    };
    if let Some(n) = o.max_fps {
        if n > 1000 {
            refused.push(format!("A frame cap of {n} is above 1000."));
        } else {
            out.max_fps = Some(n);
        }
    }
    if let Some(chain) = &o.chain {
        let mut kept = Vec::with_capacity(chain.len());
        if chain.is_empty() {
            refused.push("An empty renderer order.".to_owned());
        }
        let cat = wtm_catalog::compiled().ok();
        for r in chain {
            let known = cat.as_ref().map(|c| {
                c.catalog()
                    .renderers
                    .renderers
                    .iter()
                    .find(|x| &x.id == r)
                    .map(|x| x.kind)
            });
            match known {
                Some(None) => refused.push(format!("`{r}` is not a renderer jmac knows.")),
                Some(Some(wtm_model::RendererKind::VulkanDriver)) => {
                    refused.push(format!("`{r}` is a Vulkan driver, not a renderer."));
                }
                // Known, or no catalog to check against.
                Some(Some(_)) | None => kept.push(r.clone()),
            }
        }
        if !kept.is_empty() {
            for api in apis {
                out.chains.insert(*api, kept.clone());
            }
        }
    }
    for pair in o.env.iter().flatten() {
        if !wtm_compat::vocab::is_env_key(&pair.key) {
            refused.push(format!(
                "`{}` is not an environment variable name.",
                pair.key
            ));
        } else if let Some(why) = wtm_compat::vocab::env_reserved(&pair.key) {
            refused.push(format!("`{}` cannot be overridden: {why}.", pair.key));
        } else {
            out.set_env(&pair.key, Some(pair.value.clone()));
        }
    }
    if let Some(on) = o.dxr {
        out.set_dxr(on);
    }
    if let Some(on) = o.d3dmetal_mtl4 {
        out.set_d3dmetal_mtl4(on);
    }
    if let Some(args) = &o.args {
        let (bad, ok): (Vec<&String>, Vec<&String>) = args
            .iter()
            .partition(|a| wtm_compat::vocab::FORBIDDEN_ARGS.contains(&a.as_str()));
        for a in bad {
            refused.push(format!(
                "`{a}` is never passed to a game or the Steam client."
            ));
        }
        out.args = Some(ok.into_iter().cloned().collect());
    }
    (out, refused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiring::Seams;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wtm-compat-svc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn repo_recipes() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../recipes")
    }

    #[tokio::test]
    async fn bundled_recipes_lint_clean() {
        let s = Services::for_tests(Seams::default());
        let r = recipe_lint(&s, None).await.unwrap();
        assert!(r.files >= 15, "{}", r.files);
        assert_eq!(r.problems, Vec::new());
        // The checked-in tree is the same set.
        let r = recipe_lint(&s, Some(repo_recipes().display().to_string()))
            .await
            .unwrap();
        assert_eq!(r.problems, Vec::new());
        assert_eq!(r.errors(), 0);
    }

    #[tokio::test]
    async fn lint_reports_files_by_their_own_path() {
        let s = Services::for_tests(Seams::default());
        let d = tmp("lint");
        std::fs::create_dir_all(d.join("steam")).unwrap();
        std::fs::write(
            d.join("steam/42.toml"),
            "schema = 1\nid = \"x\"\ntitle = \"X\"\nlicense = \"MIT\"\nrev = 1\n[match]\nsteam_appids = [42]\n[graphics]\nd3d11 = [\"nope\"]\n",
        )
        .unwrap();
        std::fs::write(d.join("README.md"), "notes").unwrap();
        std::fs::write(d.join(".DS_Store"), [0xff, 0xfe]).unwrap();
        let r = recipe_lint(&s, Some(d.display().to_string()))
            .await
            .unwrap();
        assert_eq!(r.files, 1);
        let file = d.join("steam/42.toml").display().to_string();
        let msgs: Vec<(&str, LintLevel, &str)> = r
            .problems
            .iter()
            .map(|p| (p.file.as_str(), p.level, p.message.as_str()))
            .collect();
        assert!(
            msgs.iter()
                .any(|(f, l, m)| *f == file && *l == LintLevel::Error && m.contains("CC0-1.0")),
            "{msgs:#?}"
        );
        assert!(
            msgs.iter()
                .any(|(_, _, m)| m.contains("`nope` is not a catalog renderer")),
            "{msgs:#?}"
        );
        // A root needs global.toml and the Steam client's recipe.
        let global = d.join("global.toml").display().to_string();
        assert!(msgs.iter().any(|(f, _, _)| *f == global), "{msgs:#?}");
        assert_eq!(r.errors(), 4, "{msgs:#?}");
        // The `steam/` directory alone, and the file alone, are parts: no missing-file errors.
        let r = recipe_lint(&s, Some(d.join("steam").display().to_string()))
            .await
            .unwrap();
        assert_eq!(r.errors(), 2, "{:#?}", r.problems);
        let r = recipe_lint(&s, Some(file.clone())).await.unwrap();
        assert_eq!(r.errors(), 2, "{:#?}", r.problems);
        let missing = recipe_lint(&s, Some(d.join("nope").display().to_string()))
            .await
            .unwrap_err();
        assert_eq!(missing.kind, ErrorKind::NotFound);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn explain_by_store_id_while_the_library_is_a_stub() {
        let s = Services::for_tests(Seams::default());
        let v = recipe_explain(&s, GameId::steam(588430)).await.unwrap();
        assert_eq!(v.recipe.as_deref(), Some("fallout-shelter"));
        assert_eq!(v.rev.as_deref(), Some("2"));
        // The recipe's own rating (a recorded verdict once it has `[[tested]]` rows).
        let recipe = wtm_compat::compiled()
            .unwrap()
            .find(&wtm_compat::GameKey::of_id(&GameId::steam(588430)))
            .unwrap();
        assert_eq!(v.rating, recipe.rating);
        assert_eq!(
            v.layers.iter().map(Layer::key).collect::<Vec<_>>(),
            ["global", "recipe:fallout-shelter@2"]
        );
        let v = recipe_explain(&s, GameId::steam(3132990)).await.unwrap();
        assert_eq!(
            v.flags.iter().map(|f| f.as_str()).collect::<Vec<_>>(),
            ["drm-denuvo"]
        );
        let v = recipe_explain(&s, GameId::steam(1)).await.unwrap();
        assert_eq!(v.recipe, None);
        assert_eq!(v.layers, [Layer::Global]);
    }

    #[test]
    fn the_user_layer_from_the_overrides_sheet() {
        let dto = UserOverridesDto {
            chain: Some(vec![RendererId::new("dxvk-macos-1.10.3").unwrap()]),
            sync: Some(SyncMode::Server),
            env: Some(vec![EnvPair {
                key: "DXVK_HUD".into(),
                value: "fps".into(),
            }]),
            ..UserOverridesDto::default()
        };
        let o = user_overlay(&dto, &[GfxApi::D3d11]).unwrap();
        assert_eq!(o.chains[&GfxApi::D3d11][0].as_str(), "dxvk-macos-1.10.3");
        assert_eq!(o.env["DXVK_HUD"].value.as_deref(), Some("fps"));
        let user = UserLayer {
            file: "config.toml".into(),
            overlay: o,
        };
        let key = GameKey::of_id(&GameId::steam(588430));
        let r = resolve_for(Subject::Key(&key), Facts::default(), Some(&user)).unwrap();
        assert_eq!(r.config.sync.layer, Layer::User);
        assert_eq!(r.layers.last(), Some(&Layer::User));
        for bad in ["WINEPREFIX", "DYLD_LIBRARY_PATH", "1X"] {
            let dto = UserOverridesDto {
                env: Some(vec![EnvPair {
                    key: bad.into(),
                    value: "x".into(),
                }]),
                ..UserOverridesDto::default()
            };
            assert_eq!(
                user_overlay(&dto, &[]).unwrap_err().kind,
                ErrorKind::InvalidInput,
                "{bad}"
            );
        }
        let dto = UserOverridesDto {
            args: Some(vec!["-cef-enable-debugging".into()]),
            ..UserOverridesDto::default()
        };
        assert!(user_overlay(&dto, &[]).is_err());
    }

    /// [`launch_config`]'s config with no data root, learned overlay or second pass (the stub's
    /// behaviour today).
    fn launch_config_today(
        subject: Subject<'_>,
        scan: &ApiProfile,
        renderer: Option<&RendererId>,
        args: &[String],
    ) -> Result<EffectiveConfig, CoreError> {
        let nowhere = Path::new("/nonexistent/wintomac-data");
        launch_config(nowhere, subject, scan, renderer, args, None, None).map(|c| c.config)
    }

    /// A data root of its own (removed when dropped).
    fn data_root() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    /// C1, D1: the stored user layer round-trips, sits under the command line, wins over the
    /// recipe, and refuses what no layer may set; an all-`None` layer removes the file; a damaged
    /// file is an error, never "no overrides".
    #[test]
    fn the_stored_user_layer_round_trips_and_wins_over_the_recipe() {
        let d = data_root();
        let id = GameId::steam(588430);
        assert_eq!(overrides_get(d.path(), &id).unwrap(), None);
        let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
        let dto = UserOverridesDto {
            chain: Some(vec![dxvk.clone()]),
            sync: Some(SyncMode::Server),
            env: Some(vec![EnvPair {
                key: "DXVK_HUD".into(),
                value: "fps".into(),
            }]),
            max_fps: Some(60),
            cursor_clipping: Some(true),
            dxr: Some(true),
            d3dmetal_mtl4: Some(false),
            launch_variant: Some(1),
            source: Some(Platform::Windows),
            ..UserOverridesDto::default()
        };
        overrides_set(d.path(), &id, &dto).unwrap();
        let path = wtm_store::Paths::custom(d.path()).game_overrides(&id);
        assert!(path.ends_with("games/steam-588430/overrides.toml"));
        assert_eq!(
            overrides_get(d.path(), &id).unwrap(),
            Some(UserOverridesView::from(&dto))
        );
        // The layer reaches the launch: above the recipe, below the command line.
        let key = GameKey::of_id(&id);
        let game = wtm_model::GameView {
            id: id.clone(),
            slug: "fallout-shelter".into(),
            title: "Fallout Shelter".into(),
            install: None,
            drm: wtm_model::DrmKind::Steamworks,
            steam_appid: Some(588430),
        };
        let lc = launch_config(
            d.path(),
            Subject::Game(&game),
            &unity_d3d11(),
            None,
            &[],
            None,
            None,
        )
        .unwrap();
        let c = &lc.config;
        assert_eq!(c.sync.layer, Layer::User);
        assert_eq!(c.sync.origin.file, "games/steam-588430/overrides.toml");
        assert_eq!(
            c.graphics.chains[&GfxApi::D3d11].value,
            std::slice::from_ref(&dxvk)
        );
        assert_eq!(c.graphics.max_fps.value, Some(60));
        assert_eq!(c.native_feel.cursor_clipping.value, Some(true));
        let env = |k: &str| {
            c.env
                .iter()
                .find(|e| e.value.key == k)
                .map(|e| e.value.value.clone())
        };
        assert_eq!(env("DXVK_HUD"), Some(Some("fps".into())));
        assert_eq!(env("D3DM_SUPPORT_DXR"), Some(Some("1".into())));
        assert_eq!(env("D3DM_MTL4"), Some(None), "false unsets it");
        assert!(
            matches!(c.steam_launch.layer, Layer::Recipe { .. }),
            "the recipe stays below"
        );
        let lc = launch_config(
            d.path(),
            Subject::Game(&game),
            &unity_d3d11(),
            None,
            &["-x".into()],
            None,
            None,
        )
        .unwrap();
        assert_eq!(lc.config.launch.value.args, ["-x"]);
        assert_eq!(
            lc.config.sync.origin.file,
            "command line + games/steam-588430/overrides.toml"
        );
        // A key alone has no stored layer.
        let lc = launch_config(
            d.path(),
            Subject::Key(&key),
            &unity_d3d11(),
            None,
            &[],
            None,
            None,
        )
        .unwrap();
        assert!(!matches!(lc.config.sync.layer, Layer::User));
        // Reserved keys and bad values are refused, and nothing is written.
        for bad in [
            UserOverridesDto {
                env: Some(vec![EnvPair {
                    key: "WINEPREFIX".into(),
                    value: "/x".into(),
                }]),
                ..UserOverridesDto::default()
            },
            UserOverridesDto {
                env: Some(vec![EnvPair {
                    key: "D3DM_MTL4".into(),
                    value: "1".into(),
                }]),
                ..UserOverridesDto::default()
            },
            UserOverridesDto {
                args: Some(vec!["-cef-enable-debugging".into()]),
                ..UserOverridesDto::default()
            },
            UserOverridesDto {
                max_fps: Some(5000),
                ..UserOverridesDto::default()
            },
            UserOverridesDto {
                chain: Some(vec![RendererId::new("no-such-renderer").unwrap()]),
                ..UserOverridesDto::default()
            },
        ] {
            let e = overrides_set(d.path(), &id, &bad).unwrap_err();
            assert_eq!(e.kind, ErrorKind::InvalidInput, "{bad:?}");
        }
        assert_eq!(
            overrides_get(d.path(), &id).unwrap(),
            Some(UserOverridesView::from(&dto)),
            "a refused set keeps the stored layer"
        );
        // All `None` removes the layer.
        overrides_set(d.path(), &id, &UserOverridesDto::default()).unwrap();
        assert!(!path.exists());
        assert_eq!(overrides_get(d.path(), &id).unwrap(), None);
        // A damaged file is an error.
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "schema = 1\nnot_a_key = 3\n").unwrap();
        assert_eq!(
            overrides_get(d.path(), &id).unwrap_err().kind,
            ErrorKind::Integrity
        );
        assert!(
            launch_config(
                d.path(),
                Subject::Game(&game),
                &unity_d3d11(),
                None,
                &[],
                None,
                None
            )
            .is_err()
        );
    }

    /// Saves of one game's layer from many threads at once: each succeeds, the file is always one
    /// whole layer (a reader never sees a part), and no temp file is left behind.
    #[test]
    fn concurrent_saves_never_share_a_temp_file() {
        let d = data_root();
        let id = GameId::steam(588430);
        let path = wtm_store::Paths::custom(d.path()).game_overrides(&id);
        std::thread::scope(|sc| {
            for n in 0..8u32 {
                let (data, id) = (d.path(), &id);
                sc.spawn(move || {
                    for i in 0..20u32 {
                        let dto = UserOverridesDto {
                            max_fps: Some(30 + n * 20 + i),
                            ..UserOverridesDto::default()
                        };
                        overrides_set(data, id, &dto).unwrap();
                        assert!(overrides_get(data, id).unwrap().is_some());
                    }
                });
            }
        });
        assert!(overrides_get(d.path(), &id).unwrap().is_some());
        let left: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n.to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// A stored layer this build's catalog or vocabulary moved past since it was saved (a
    /// renderer id a version bump replaced, a variable or an argument refused later): each stale
    /// entry is left out of the plan, the rest still applies, and the game still plans; the sheet
    /// shows the file as stored.
    #[test]
    fn a_stale_stored_entry_is_left_out_and_the_game_still_plans() {
        let d = data_root();
        let id = GameId::steam(588430);
        let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
        let gone = RendererId::new("winemetalgl-3.6.0").unwrap();
        let pair = |k: &str, v: &str| EnvPair {
            key: k.into(),
            value: v.into(),
        };
        let stale = UserOverridesDto {
            chain: Some(vec![gone.clone(), dxvk.clone()]),
            env: Some(vec![pair("D3DM_MTL4", "1"), pair("DXVK_HUD", "fps")]),
            args: Some(vec!["-cef-enable-debugging".into(), "-y".into()]),
            max_fps: Some(5000),
            sync: Some(SyncMode::Server),
            ..UserOverridesDto::default()
        };
        assert!(user_overlay(&stale, &[]).is_err(), "a save refuses it");
        let path = wtm_store::Paths::custom(d.path()).game_overrides(&id);
        let store = |o: &UserOverridesDto| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, toml::to_string(&OverridesFile::of(o)).unwrap()).unwrap();
        };
        store(&stale);
        assert_eq!(
            overrides_get(d.path(), &id).unwrap(),
            Some(UserOverridesView::from(&stale))
        );
        let game = wtm_model::GameView {
            id: id.clone(),
            slug: "fallout-shelter".into(),
            title: "Fallout Shelter".into(),
            install: None,
            drm: wtm_model::DrmKind::Steamworks,
            steam_appid: Some(588430),
        };
        let plan = || {
            launch_config(
                d.path(),
                Subject::Game(&game),
                &unity_d3d11(),
                None,
                &[],
                None,
                None,
            )
            .unwrap()
        };
        let lc = plan();
        let c = &lc.config;
        assert_eq!(c.sync.layer, Layer::User);
        assert_eq!(
            c.graphics.chains[&GfxApi::D3d11].value,
            std::slice::from_ref(&dxvk)
        );
        assert_ne!(c.graphics.max_fps.value, Some(5000));
        let user_env = |k: &str| {
            c.env
                .iter()
                .find(|e| e.value.key == k && e.layer == Layer::User)
                .map(|e| e.value.value.clone())
        };
        assert_eq!(user_env("DXVK_HUD"), Some(Some("fps".into())));
        assert_eq!(user_env("D3DM_MTL4"), None);
        let args = &c.launch.value.args;
        assert!(args.iter().any(|a| a == "-y"), "{args:?}");
        assert!(
            !args.iter().any(|a| a == "-cef-enable-debugging"),
            "{args:?}"
        );
        // A chain of renderers this build no longer has leaves the selection table's order.
        store(&UserOverridesDto {
            chain: Some(vec![gone]),
            ..UserOverridesDto::default()
        });
        let lc = plan();
        assert!(
            lc.config
                .graphics
                .chains
                .get(&GfxApi::D3d11)
                .is_none_or(|e| e.layer != Layer::User),
            "{:?}",
            lc.config.graphics.chains
        );
    }

    /// C1: the second pass's routed facts reach the resolver: a `[[variant]] when.renderer` holds
    /// only once the renderer is known, and the learned slot still applies.
    #[test]
    fn the_second_pass_applies_renderer_variants() {
        let files = [
            SourceFile::bundled("global.toml", "schema = 1\nlicense = \"CC0-1.0\"\n"),
            SourceFile::bundled(
                "other/steam-client.toml",
                "schema = 1\nid = \"steam-client\"\ntitle = \"S\"\nlicense = \"CC0-1.0\"\nrev = 1\n[match]\nsteam_client = true\n",
            ),
            SourceFile::bundled(
                "steam/42.toml",
                "schema = 1\nid = \"t\"\ntitle = \"T\"\nlicense = \"CC0-1.0\"\nrev = 1\n\
                 [match]\nsteam_appids = [42]\n\
                 [[variant]]\nwhen = { renderer = [\"d3dmetal\"] }\n[variant.graphics.d3dmetal]\nmtl4 = true\n",
            ),
        ];
        let db = RecipeDb::from_sources(&files, Scope::Root).unwrap();
        let d = data_root();
        let key = GameKey::of_id(&GameId::steam(42));
        let first = launch_config_in(
            &db,
            d.path(),
            Subject::Key(&key),
            &unity_d3d11(),
            None,
            &[],
            None,
            None,
        )
        .unwrap();
        assert!(first.resolution.variants.is_empty());
        let facts = Facts {
            renderer: Some(RendererId::new("d3dmetal").unwrap()),
            ..Facts::default()
        };
        let learned = Overlay {
            sync: Some(SyncMode::Server),
            ..Overlay::default()
        };
        let second = launch_config_in(
            &db,
            d.path(),
            Subject::Key(&key),
            &unity_d3d11(),
            None,
            &[],
            Some(&learned),
            Some(&facts),
        )
        .unwrap();
        assert_eq!(second.resolution.variants, [0]);
        let mtl4 = second
            .config
            .env
            .iter()
            .find(|e| e.value.key == "D3DM_MTL4")
            .unwrap();
        assert_eq!(mtl4.value.value.as_deref(), Some("1"));
        assert_eq!(mtl4.layer, Layer::Variant(0));
        assert_eq!(mtl4.origin.key, "variant[0].graphics.d3dmetal.mtl4");
        assert_eq!(second.config.sync.layer, Layer::Learned);
        assert_eq!(second.resolution.rating, Rating::Untested);
    }

    fn lane(runtime: &str) -> wtm_compat::LaneFacts {
        wtm_compat::LaneFacts {
            lane: wtm_model::LaneId::new("cx").unwrap(),
            runtime: wtm_model::ArtifactId::new(runtime).unwrap(),
            msync: true,
        }
    }

    /// §14 "Staleness" through the C1 seam: Fallout Shelter's rows (sikarugir-11.0_1, macOS 26;
    /// dxmt-0.80, dxvk-macos-1.10.3 and d3dmetal) cover this build on macOS 26 and not on 27 or on
    /// wined3d-gl, which no row names; the badge names the newest row (DXMT, 2026-11-22); without
    /// the routed facts there is no badge.
    #[test]
    fn rating_for_compares_the_rows_with_the_plan() {
        let nowhere = Path::new("/nonexistent/wintomac-data");
        let key = GameKey::of_id(&GameId::steam(588430));
        let lc = launch_config_today(Subject::Key(&key), &unity_d3d11(), None, &[]).unwrap();
        let r = resolve_for(Subject::Key(&key), Facts::default(), None).unwrap();
        assert_eq!(lc.recipe.as_deref(), Some("fallout-shelter@2"));
        let facts = |renderer: &str, macos: &str| Facts {
            lane: Some(lane("runtime/sikarugir-11.0_1")),
            renderer: Some(RendererId::new(renderer).unwrap()),
            macos: Some(macos.parse().unwrap()),
            ..Facts::default()
        };
        assert_eq!(
            rating_for(nowhere, &r, &facts("dxmt-0.80", "26.6.2")),
            (Rating::Platinum, None)
        );
        let (rating, badge) = rating_for(nowhere, &r, &facts("dxmt-0.80", "27.1"));
        assert_eq!(rating, Rating::Platinum);
        let badge = badge.expect("stale on another macOS major");
        assert_eq!(badge.badge, "untested-on-this-build");
        assert_eq!(badge.label, "Untested on this build");
        assert!(badge.tested_on.unwrap().contains("dxmt-0.80"));
        assert_eq!(
            rating_for(nowhere, &r, &facts("dxvk-macos-1.10.3", "26.6.2")),
            (Rating::Platinum, None)
        );
        assert!(
            rating_for(nowhere, &r, &facts("wined3d-gl", "26.6"))
                .1
                .is_some()
        );
        assert_eq!(
            rating_for(nowhere, &r, &Facts::default()),
            (Rating::Platinum, None)
        );
        // No recipe: untested, no badge.
        let none = resolve_for(
            Subject::Key(&GameKey::of_id(&GameId::steam(1))),
            Facts::default(),
            None,
        )
        .unwrap();
        assert_eq!(
            rating_for(nowhere, &none, &facts("dxmt-0.80", "26.6")),
            (Rating::Untested, None)
        );
    }

    /// D2/D3: the anti-cheat verdict comes from the side-car under `$DATA/compat`; the page's flags
    /// come from the recipe and the scan, blocking ones first.
    #[test]
    fn anticheat_and_flag_views_come_from_their_sources() {
        let d = data_root();
        assert_eq!(
            anticheat_for(d.path(), 359_550),
            None,
            "no side-car, no verdict"
        );
        let s = wtm_compat::anticheat::build(
            r#"[{"name":"Siege","status":"Denied","anticheats":["BattlEye"],"storeIds":{"steam":"359550"}}]"#,
            "202610",
            wtm_compat::anticheat::Source {
                component: "component/areweanticheatyet-20261024".into(),
                url: "x".into(),
                sha256: "0".repeat(64),
            },
        )
        .unwrap();
        std::fs::create_dir_all(d.path().join("compat")).unwrap();
        std::fs::write(d.path().join("compat").join(s.file_name()), s.to_text()).unwrap();
        assert_eq!(
            anticheat_for(d.path(), 359_550),
            Some(AnticheatSupport::NotSupported)
        );
        let key = GameKey::of_id(&GameId::steam(3132990));
        let c = launch_config_today(Subject::Key(&key), &unity_d3d11(), None, &[]).unwrap();
        let scan = ApiProfile {
            anticheat: vec!["eac".into()],
            redists: vec!["unknown:Foo/1.0/fooinst.exe".into()],
            ..unity_d3d11()
        };
        let v = flag_views(d.path(), &c, &scan);
        let flags: Vec<(&str, FlagSeverity)> =
            v.iter().map(|f| (f.flag.as_str(), f.severity)).collect();
        assert!(
            flags.contains(&("drm-denuvo", FlagSeverity::Warns)),
            "{flags:?}"
        );
        assert!(
            v.iter()
                .all(|f| !f.label.is_empty() && !f.explanation.is_empty())
        );
        let order: Vec<FlagSeverity> = v.iter().map(|f| f.severity).collect();
        let mut sorted = order.clone();
        sorted.sort_by_key(|s| match s {
            FlagSeverity::Blocks => 0,
            FlagSeverity::Warns => 1,
            FlagSeverity::Info => 2,
        });
        assert_eq!(order, sorted, "blocking flags first");
    }

    /// E9: the additive keys appear only when a layer sets them, before the known-issue rows; the
    /// library's own keys are left alone.
    #[test]
    fn explain_values_add_the_set_additive_keys() {
        let nowhere = Path::new("/nonexistent/wintomac-data");
        let key = GameKey::of_id(&GameId::steam(588430));
        let mut c = launch_config_today(Subject::Key(&key), &unity_d3d11(), None, &[]).unwrap();
        let planned = vec![
            ExplainedValue {
                key: "runtime.id".into(),
                value: "runtime/sikarugir-11.0_1".into(),
                layer: Layer::Global,
                origin: Origin::builtin("runtime"),
            },
            ExplainedValue {
                key: "known_issue[0]".into(),
                value: "32bit-only".into(),
                layer: Layer::Global,
                origin: Origin::builtin("known_issues"),
            },
        ];
        assert_eq!(explain_values(nowhere, &c, planned.clone()), planned);
        c.winetricks = Effective::new(
            vec!["vcrun2010".into()],
            Layer::User,
            Origin::new("command line", "winetricks.verbs"),
        );
        c.registry.push(Effective::new(
            wtm_model::RegOp {
                hive: wtm_model::Hive::User,
                key: "Software\\Wine\\Direct3D".into(),
                value: "csmt".into(),
                data: Some(wtm_model::RegData::Dword(0)),
            },
            Layer::User,
            Origin::new("command line", "registry"),
        ));
        let v = explain_values(nowhere, &c, planned.clone());
        let keys: Vec<&str> = v.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "runtime.id",
                "registry.HKEY_CURRENT_USER\\Software\\Wine\\Direct3D\\csmt",
                "winetricks.verbs",
                "known_issue[0]"
            ]
        );
    }

    /// The compat index row of a game follows its resolution and the routed facts, only on a root
    /// with a state database, and a row of another recipe set is not returned.
    #[test]
    fn index_match_writes_the_games_row() {
        let d = data_root();
        let game = wtm_model::GameView {
            id: GameId::steam(588430),
            slug: "fallout-shelter".into(),
            title: "Fallout Shelter".into(),
            install: None,
            drm: wtm_model::DrmKind::Steamworks,
            steam_appid: Some(588430),
        };
        let r = resolve_for(Subject::Game(&game), Facts::default(), None).unwrap();
        let facts = Facts {
            lane: Some(lane("runtime/sikarugir-11.0_1")),
            renderer: Some(RendererId::new("dxmt-0.80").unwrap()),
            macos: Some("26.6".parse().unwrap()),
            ..Facts::default()
        };
        index_match(d.path(), &game, &r, &facts).unwrap();
        let paths = wtm_store::Paths::custom(d.path());
        assert!(!paths.state_db().exists(), "no state database, no index");
        drop(wtm_store::StateDb::open(&paths.state_db()).unwrap());
        index_match(d.path(), &game, &r, &facts).unwrap();
        let db = wtm_store::StateDb::open(&paths.state_db()).unwrap();
        let row = db
            .compat_match_get(&game.id, wtm_compat::compiled_digest())
            .unwrap()
            .unwrap();
        assert_eq!(row.recipe_id.as_deref(), Some("fallout-shelter"));
        assert_eq!(row.recipe_rev, Some(2));
        assert_eq!(row.rating, Rating::Platinum);
        assert!(row.tested_on_build);
        assert!(
            db.compat_match_get(&game.id, "0000000000000000")
                .unwrap()
                .is_none()
        );
    }

    /// The winetricks stage runs no verb that has not run on macOS (`vcrun2012` is untested; only
    /// `vcrun2010` is tested, by kickoff Q5) and none off the allowlist (`dotnet48`).
    #[tokio::test]
    async fn the_stage_runs_no_untested_verb() {
        let cat = wtm_catalog::compiled().unwrap().catalog();
        let verbs: std::collections::BTreeSet<String> =
            ["vcrun2012".to_owned(), "dotnet48".to_owned()].into();
        let (run, skipped) = winetricks::runnable(cat, &verbs);
        assert!(run.is_empty(), "{run:?}");
        assert_eq!(skipped.len(), 2);
    }

    /// D4: the hint commands answer from the side-cars on a fresh root (no fetch: `protondb_online`
    /// is off outside production), and write nothing there.
    #[tokio::test]
    async fn hint_commands_answer_from_the_side_cars_and_fetch_nothing() {
        let s = Services::for_tests(Seams::default());
        assert!(
            !crate::services::system::settings_get(&s)
                .await
                .unwrap()
                .protondb_online
        );
        assert_eq!(protondb_hint(&s, 588430).await.unwrap(), None);
        assert_eq!(anticheat_hint(&s, 588430).await.unwrap(), None);
        assert!(anticheat_hint(&s, 0).await.is_err());
        assert!(!s.root.data.join("compat").exists());
    }

    fn unity_d3d11() -> ApiProfile {
        ApiProfile {
            apis: [GfxApi::D3d11].into_iter().collect(),
            bitness: Some(wtm_model::Bitness::X64),
            engine: Some("unity".into()),
            ..ApiProfile::default()
        }
    }

    /// What `game explain steam:588430` prints once the library resolves through `launch_config`
    /// (`<key>.layer=<layer>` lines, `print_values`): the WP-3.4 accept line's `layer=recipe`.
    #[test]
    fn fallout_shelter_explains_values_from_its_recipe() {
        let key = GameKey::of_id(&GameId::steam(588430));
        let c = launch_config_today(Subject::Key(&key), &unity_d3d11(), None, &[]).unwrap();
        assert_eq!(c.recipe.as_deref(), Some("fallout-shelter@2"));
        let lines: Vec<String> = wtm_compat::explain::values(&c)
            .iter()
            .map(|v| format!("{}.layer={}", v.key, v.layer.key()))
            .collect();
        for key in ["runtime.needs_steam_client", "steam.launch"] {
            assert!(
                lines.contains(&format!("{key}.layer=recipe:fallout-shelter@2")),
                "{lines:#?}"
            );
        }
        assert!(lines.iter().any(|l| l.contains("layer=recipe")));
        // The Unity profile sits below it.
        assert!(
            lines.contains(&"graphics.api_switch.layer=engine:unity".to_owned()),
            "{lines:#?}"
        );
        // A game without a recipe shows none.
        let key = GameKey::of_id(&GameId::steam(1));
        let none = launch_config_today(Subject::Key(&key), &unity_d3d11(), None, &[]).unwrap();
        assert!(
            !wtm_compat::explain::values(&none)
                .iter()
                .any(|v| v.layer.key().starts_with("recipe:"))
        );
    }

    #[test]
    fn launch_config_puts_the_command_line_above_the_recipe() {
        let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
        let key = GameKey::of_id(&GameId::steam(588430));
        let c = launch_config_today(
            Subject::Key(&key),
            &unity_d3d11(),
            Some(&dxvk),
            &["-x".into()],
        )
        .unwrap();
        let chain = &c.graphics.chains[&GfxApi::D3d11];
        assert_eq!(chain.value, [dxvk]);
        assert_eq!(chain.layer, Layer::User);
        assert_eq!(chain.origin.file, "command line");
        assert_eq!(c.launch.value.args, ["-x"]);
        assert_eq!(c.launch.layer, Layer::User);
        // The recipe's values below the user layer stay.
        assert!(matches!(c.steam_launch.layer, Layer::Recipe { .. }));
        // A local game matches its recipe by the exe's file name; the command line's arguments
        // follow the Steam client recipe's when it is the subject.
        let local = GameKey::of_exe("/Users/x/Godot/Godot_v4.7.2-stable_win64_console.exe");
        let godot = launch_config_today(
            Subject::Key(&local),
            &ApiProfile::default(),
            None,
            &["--rendering-driver".into(), "vulkan".into()],
        )
        .unwrap();
        assert_eq!(godot.recipe.as_deref(), Some("godot@2"));
        assert_eq!(godot.launch.value.args, ["--rendering-driver", "vulkan"]);
        let client = launch_config_today(
            Subject::SteamClient,
            &ApiProfile::default(),
            None,
            &["-silent".into()],
        )
        .unwrap();
        let args = &client.launch.value.args;
        assert_eq!(args.last().map(String::as_str), Some("-silent"));
        assert!(
            args.len() > 1
                && args[..args.len() - 1]
                    .iter()
                    .all(|a| a.starts_with("-cef") || a == "-no-cef-sandbox"),
            "{args:?}"
        );
        assert!(
            launch_config_today(
                Subject::Key(&key),
                &unity_d3d11(),
                None,
                &["-cef-enable-debugging".into()]
            )
            .is_err()
        );
    }

    /// The real scan (`wtm_pe::scan_manifest`) over a depot file list with the compiled catalog
    /// maps Steam's redist layouts to `catalog/redists.toml` ids, and keeps the rest unknown.
    #[test]
    fn the_scan_maps_redist_layouts_through_the_compiled_catalog() {
        let cat = wtm_catalog::compiled().unwrap().catalog();
        let files = wtm_pe::FileIndex::from_list([
            "Game.exe",
            "steam_api64.dll",
            "_CommonRedist/vcredist/2010/vcredist_x86.exe",
            "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
            "_CommonRedist/vcredist/2019/VC_redist.x86.exe",
            "_CommonRedist/DirectX/Jun2010/DXSETUP.exe",
            "_CommonRedist/DirectX/Jun2010/Jun2010_d3dx9_43_x64.cab",
            "_CommonRedist/DotNet/4.8/ndp48-x86-x64-allos-enu.exe",
            "_CommonRedist/PhysX/9.13.0604/PhysX-9.13.0604-SystemSoftware-Legacy.msi",
            "_CommonRedist/XNA/4.0/xnafx40_redist.msi",
            "_CommonRedist/OpenAL/2.0.7.0/oalinst.exe",
        ]);
        let p = wtm_pe::scan_manifest(
            &files,
            &wtm_pe::ManifestLaunch::default(),
            &wtm_pe::ScanCatalog::new(cat),
        );
        assert_eq!(
            p.redists,
            [
                "directx-jun2010",
                "dotnet48",
                "physx-legacy",
                "unknown:OpenAL/2.0.7.0/oalinst.exe",
                "vcrun2010-x86",
                "vcrun2022-x64",
                "vcrun2022-x86",
                "xna40",
            ]
        );
    }
}
