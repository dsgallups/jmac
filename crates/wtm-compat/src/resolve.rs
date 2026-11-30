//! `resolve()`: the effective configuration of one launch, built layer by layer with provenance
//! (ARCHITECTURE §14). Pure: no I/O, no clock, no randomness; equal inputs give equal outputs.
//!
//! **Layers**, lowest first: the compiled-in defaults and `recipes/global.toml` (`Global`) → the
//! lane's facts (`Lane`) → the engine profile matched by `ApiProfile.engine` (`Engine`) → the
//! game's recipe (`Recipe`) → its matching `[[variant]]`s in file order (`Variant(i)`) → the
//! learned slot (`Learned`, filled from M4) → the user's overrides (`User`).
//!
//! **One merge rule per value** ([`Effective::layer_over`]): a value from a higher layer replaces
//! the lower one, a later value from the same layer replaces an earlier one, and a layer that does
//! not set a value never masks a lower one. Keyed values merge per key: `env` per variable,
//! `dll_overrides` per DLL, `registry` per (hive, key, value name), `files` per (path, section,
//! key), renderer chains per API, `graphics.dxmt_conf` per option, `launch.replace_exe` per file.
//! Two values are one setting each:
//! - `runtime.lane` + `runtime.pin` (`LanePreference`): a layer that sets the lane without a pin
//!   drops a lower layer's pin (a pin belongs to its lane);
//! - `[launch]` (`LaunchArgs`): merged per field, carrying the layer of its highest field.
//!
//! **Variants and the renderer.** A `when.renderer` variant needs the chosen renderer
//! ([`Facts::renderer`]), which the planner picks from this very config. The composer resolves
//! without it, plans, and when the chosen renderer makes a variant match, resolves again with it
//! and plans again. Lint forbids such a variant from setting anything the choice depends on
//! (chains, `api_switch`, the Vulkan driver, the experimental tier, the lane, a pin), so the
//! second plan keeps the renderer.

use crate::db::{GameKey, RecipeDb};
use crate::overlay::Overlay;
use crate::recipe::{Recipe, When};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use wtm_model::{
    ApiProfile, ArtifactId, Bitness, BuildFingerprint, DllName, DllOverride, Effective,
    EffectiveConfig, EnvSetting, FileEdit, GameView, GfxApi, Hive, LaneId, LanePreference,
    LaunchArgs, Layer, MacVersion, Millis, Origin, Rating, RegOp, RendererId, RuntimeSpec,
    TestRecord,
};

/// The origin file of the learned layer.
pub const LEARNED_FILE: &str = "learned";

/// The renderer `graphics.d3dmetal.esync_hint` applies to.
pub const D3DMETAL: &str = "d3dmetal";

/// What `resolve()` resolves for.
#[derive(Debug, Clone, Copy)]
pub enum Subject<'a> {
    /// A library game: matched by its store id, entry exe and build fingerprint.
    Game(&'a GameView),
    /// A matching key alone (`recipe explain <id>`, `plan --exe`).
    Key(&'a GameKey),
    /// The Windows Steam client (`match.steam_client = true`).
    SteamClient,
    /// No recipe at all (tools, canaries): the global layers, the lane, learned and user.
    Nothing,
}

/// The facts the lane layer and `[[variant]]` conditions read. A condition on a fact that is
/// `None` here does not hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// The scan (engine, bitness); for a `Subject::Game` without it, the installation's scan.
    pub scan: Option<ApiProfile>,
    /// The runtime the launch runs on (the `Lane` layer, `when.lane`, `when.runtime`).
    pub lane: Option<LaneFacts>,
    /// The chosen renderer (`when.renderer`, `graphics.d3dmetal.esync_hint`).
    pub renderer: Option<RendererId>,
    /// The API the launch renders (`when.api`).
    pub api: Option<GfxApi>,
    /// The host's macOS (`when.macos`).
    pub macos: Option<MacVersion>,
    /// An exported `.app` (`when.export`).
    pub export: bool,
}

/// The lane facts of one runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneFacts {
    pub lane: LaneId,
    pub runtime: ArtifactId,
    pub msync: bool,
}

impl LaneFacts {
    pub fn of(spec: &RuntimeSpec) -> LaneFacts {
        LaneFacts {
            lane: spec.lane.clone(),
            runtime: spec.artifact.id.clone(),
            msync: spec.caps.msync,
        }
    }
}

/// The user layer and the file its values are reported from (`config.toml`, a per-game file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserLayer {
    pub file: String,
    pub overlay: Overlay,
}

/// Everything `resolve()` reads.
#[derive(Debug, Clone)]
pub struct ResolveInputs<'a> {
    pub db: &'a RecipeDb,
    pub subject: Subject<'a>,
    pub facts: Facts,
    /// The learned slot (WP-4.1 fills it; `None` until then).
    pub learned: Option<&'a Overlay>,
    pub user: Option<&'a UserLayer>,
}

/// The recipe that applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeRef {
    pub id: String,
    pub rev: u32,
    pub title: String,
    pub file: String,
}

impl RecipeRef {
    /// `<id>@<rev>`, the form `LearnKey.recipe_rev` and `PlanProvenance.recipe_rev` carry.
    pub fn rev_key(&self) -> String {
        format!("{}@{}", self.id, self.rev)
    }
}

/// `resolve()`'s result with what applied: for `recipe explain` and the UI's "Why?" view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub config: EffectiveConfig,
    pub recipe: Option<RecipeRef>,
    /// The engine profile that applied.
    pub engine: Option<String>,
    /// Indexes of the matching `[[variant]]`s.
    pub variants: Vec<u16>,
    /// The layers that contributed, lowest precedence first.
    pub layers: Vec<Layer>,
    /// The recipe's rating (`untested` without a recipe).
    pub rating: Rating,
}

/// The effective configuration (ARCHITECTURE §14: `resolve(inputs) -> EffectiveConfig`).
pub fn resolve(inputs: &ResolveInputs<'_>) -> EffectiveConfig {
    resolve_explained(inputs).config
}

/// The effective configuration and what applied.
pub fn resolve_explained(inputs: &ResolveInputs<'_>) -> Resolution {
    let db = inputs.db;
    let facts = &inputs.facts;
    let (recipe, scan, fingerprint) = match inputs.subject {
        Subject::Game(g) => {
            let scan = facts
                .scan
                .clone()
                .or_else(|| g.install.as_ref().and_then(|i| i.scan.clone()));
            let key = GameKey::of_game(g);
            (db.find(&key), scan, key.fingerprint)
        }
        Subject::Key(k) => (db.find(k), facts.scan.clone(), k.fingerprint.clone()),
        Subject::SteamClient => (db.steam_client(), facts.scan.clone(), Default::default()),
        Subject::Nothing => (None, facts.scan.clone(), Default::default()),
    };
    let bitness = scan.as_ref().and_then(|s| s.bitness);

    let mut acc = Acc::new();
    let mut layers = vec![Layer::Global];
    if let Some(g) = db.global() {
        acc.apply(&g.body, &Src::new(Layer::Global, &g.file, String::new()));
    }
    if let Some(lane) = &facts.lane
        && !lane.msync
    {
        // A lane without msync runs every prefix on plain wineserver sync.
        acc.c.sync.layer_over(Effective::new(
            wtm_model::SyncMode::Server,
            Layer::Lane,
            Origin::new(
                "catalog/runtimes.toml",
                format!("{}.caps.msync", lane.runtime),
            ),
        ));
        layers.push(Layer::Lane);
    }
    let engine = scan
        .as_ref()
        .and_then(|s| s.engine.as_deref())
        .and_then(|e| db.engine(e));
    if let Some(e) = engine {
        let layer = Layer::Engine(e.engine.clone());
        acc.apply(&e.body, &Src::new(layer.clone(), &e.file, String::new()));
        layers.push(layer);
    }
    let mut variants = Vec::new();
    if let Some(r) = recipe {
        let layer = r.layer();
        acc.apply(&r.body, &Src::new(layer.clone(), &r.file, String::new()));
        layers.push(layer);
        for v in &r.variants {
            if holds(&v.when, facts, bitness, &fingerprint) {
                let layer = Layer::Variant(v.index);
                let prefix = format!("variant[{}].", v.index);
                acc.apply(&v.body, &Src::new(layer.clone(), &r.file, prefix));
                layers.push(layer);
                variants.push(v.index);
            }
        }
    }
    if let Some(l) = inputs.learned.filter(|l| !l.is_empty()) {
        acc.apply(l, &Src::new(Layer::Learned, LEARNED_FILE, String::new()));
        layers.push(Layer::Learned);
    }
    if let Some(u) = inputs.user.filter(|u| !u.overlay.is_empty()) {
        acc.apply(&u.overlay, &Src::new(Layer::User, &u.file, String::new()));
        layers.push(Layer::User);
    }
    let mut config = acc.finish(facts);
    let matched = recipe.map(recipe_ref);
    if let Some(r) = recipe {
        config.known_issues = r.known_issues.clone();
        config.tested = r.tested.clone();
    }
    // The matched recipe's `<id>@<rev>`, even when it sets no value (CCR WP-1.6 item 5).
    config.recipe = matched.as_ref().map(RecipeRef::rev_key);
    Resolution {
        config,
        recipe: matched,
        engine: engine.map(|e| e.engine.clone()),
        variants,
        layers,
        rating: recipe.map_or(Rating::Untested, |r| r.rating),
    }
}

fn recipe_ref(r: &Recipe) -> RecipeRef {
    RecipeRef {
        id: r.id.clone(),
        rev: r.rev,
        title: r.title.clone(),
        file: r.file.clone(),
    }
}

/// Whether every condition of `w` holds.
pub fn holds(
    w: &When,
    f: &Facts,
    bitness: Option<Bitness>,
    fingerprint: &BuildFingerprint,
) -> bool {
    fn any<T: PartialEq>(cond: &Option<Vec<T>>, fact: Option<&T>) -> bool {
        cond.as_ref()
            .is_none_or(|list| fact.is_some_and(|x| list.contains(x)))
    }
    any(&w.renderer, f.renderer.as_ref())
        && any(&w.lane, f.lane.as_ref().map(|l| &l.lane))
        && any(&w.runtime, f.lane.as_ref().map(|l| &l.runtime))
        && any(&w.api, f.api.as_ref())
        && w.bitness.is_none_or(|b| bitness == Some(b))
        && w.macos.is_none_or(|(min, max)| {
            f.macos
                .is_some_and(|m| min.is_none_or(|lo| m >= lo) && max.is_none_or(|hi| m <= hi))
        })
        && w.steam_buildid
            .is_none_or(|r| fingerprint.steam_buildid.is_some_and(|b| r.contains(b)))
        && any(&w.exe_sha256, fingerprint.exe_sha256.as_ref())
        && w.export.is_none_or(|e| e == f.export)
}

/// The `[[tested]]` row that covers this build, if any (§14 "Staleness"): the same lane build
/// (`sikarugir-11.0_1`, a runtime's artifact name), renderer and macOS major; the latest date
/// wins. Without one the badge reads "Untested on this build".
pub fn tested_row<'a>(
    tested: &'a [TestRecord],
    runtime: &ArtifactId,
    renderer: &RendererId,
    macos: MacVersion,
) -> Option<&'a TestRecord> {
    tested
        .iter()
        .filter(|t| {
            t.wine == runtime.name()
                && t.backend == renderer.as_str()
                && t.macos
                    .parse::<MacVersion>()
                    .is_ok_and(|m| m.major == macos.major)
        })
        .max_by(|a, b| a.date.cmp(&b.date))
}

/// Where a layer's values come from.
struct Src<'a> {
    layer: Layer,
    file: &'a str,
    /// `""` or `variant[i].`.
    prefix: String,
}

impl Src<'_> {
    fn new(layer: Layer, file: &str, prefix: String) -> Src<'_> {
        Src {
            layer,
            file,
            prefix,
        }
    }

    fn eff<T>(&self, value: T, key: &str) -> Effective<T> {
        Effective::new(
            value,
            self.layer.clone(),
            Origin::new(self.file, format!("{}{key}", self.prefix)),
        )
    }
}

fn set<T>(slot: &mut Effective<T>, value: Option<T>, src: &Src<'_>, key: &str) {
    if let Some(v) = value {
        slot.layer_over(src.eff(v, key));
    }
}

fn set_opt<T>(slot: &mut Option<Effective<T>>, value: Option<T>, src: &Src<'_>, key: &str) {
    if let Some(v) = value {
        let e = src.eff(v, key);
        match slot {
            Some(s) => s.layer_over(e),
            None => *slot = Some(e),
        }
    }
}

fn set_keyed<K: Ord, T>(map: &mut BTreeMap<K, Effective<T>>, k: K, e: Effective<T>) {
    match map.get_mut(&k) {
        Some(s) => s.layer_over(e),
        None => {
            map.insert(k, e);
        }
    }
}

/// The highest of some effective values (rank, then content; ties keep the first).
fn highest<'a, T>(items: impl Iterator<Item = &'a Effective<T>>) -> Option<&'a Effective<T>>
where
    T: 'a,
{
    items.fold(None, |best: Option<&Effective<T>>, e| match best {
        Some(b) if b.layer.precedence_cmp(&e.layer) != Ordering::Less => Some(b),
        _ => Some(e),
    })
}

/// The layers applied so far.
struct Acc {
    c: EffectiveConfig,
    env: BTreeMap<String, Effective<EnvSetting>>,
    dll: BTreeMap<DllName, Effective<DllOverride>>,
    registry: BTreeMap<(Hive, String, String), Effective<RegOp>>,
    files: BTreeMap<(String, Option<String>, String), Effective<FileEdit>>,
    dxmt: BTreeMap<String, Effective<String>>,
    esync: Option<Effective<bool>>,
    args: Option<Effective<Vec<String>>>,
    replace_exe: BTreeMap<String, Effective<String>>,
    working_dir: Option<Effective<String>>,
    first_window: Option<Effective<Millis>>,
}

impl Acc {
    fn new() -> Acc {
        Acc {
            c: EffectiveConfig::builtin_defaults(),
            env: BTreeMap::new(),
            dll: BTreeMap::new(),
            registry: BTreeMap::new(),
            files: BTreeMap::new(),
            dxmt: BTreeMap::new(),
            esync: None,
            args: None,
            replace_exe: BTreeMap::new(),
            working_dir: None,
            first_window: None,
        }
    }

    fn apply(&mut self, o: &Overlay, src: &Src<'_>) {
        let c = &mut self.c;
        // runtime.lane + runtime.pin: one setting.
        if o.lane.is_some() || o.runtime_pin.is_some() {
            let pref = LanePreference {
                lane: o.lane.clone().unwrap_or_else(|| c.lane.value.lane.clone()),
                runtime: o.runtime_pin.clone(),
            };
            let key = if o.runtime_pin.is_some() {
                "runtime.pin"
            } else {
                "runtime.lane"
            };
            c.lane.layer_over(src.eff(pref, key));
        }
        set(&mut c.sync, o.sync, src, "runtime.sync");
        let nf = &mut c.native_feel;
        set(&mut nf.retina, o.retina, src, "runtime.retina");
        set(&mut nf.log_pixels, o.dpi, src, "runtime.dpi");
        set(
            &mut nf.advertise_avx,
            o.advertise_avx,
            src,
            "runtime.advertise_avx",
        );
        set(
            &mut nf.option_is_alt,
            o.option_is_alt,
            src,
            "input.option_is_alt",
        );
        set(
            &mut nf.command_is_ctrl,
            o.command_is_ctrl,
            src,
            "input.command_is_ctrl",
        );
        set(
            &mut nf.cursor_clipping,
            o.cursor_clipping.map(Some),
            src,
            "input.cursor_clipping",
        );
        set(&mut nf.hud, o.hud, src, "graphics.hud");
        set(
            &mut c.needs_steam_client,
            o.needs_steam_client,
            src,
            "runtime.needs_steam_client",
        );
        set(&mut c.drives, o.drives, src, "runtime.drives");
        set(
            &mut c.user_dirs,
            o.user_dirs.clone(),
            src,
            "runtime.user_dirs",
        );
        let g = &mut c.graphics;
        for (api, chain) in &o.chains {
            let e = src.eff(chain.clone(), &format!("graphics.{}", api.as_str()));
            set_keyed(&mut g.chains, *api, e);
        }
        set(
            &mut g.api_switch,
            o.api_switch.clone(),
            src,
            "graphics.api_switch",
        );
        set(
            &mut g.vulkan_driver,
            o.vulkan_driver,
            src,
            "graphics.vulkan_driver",
        );
        set(
            &mut g.vendor_override,
            o.vendor_override.clone().map(Some),
            src,
            "graphics.vendor_override",
        );
        set(
            &mut g.experimental_ok,
            o.experimental_ok,
            src,
            "graphics.experimental_ok",
        );
        set(&mut g.metalfx, o.metalfx, src, "graphics.metalfx_spatial");
        set(
            &mut g.max_fps,
            o.max_fps.map(|n| (n != 0).then_some(n)),
            src,
            "graphics.max_fps",
        );
        set(
            &mut c.winetricks,
            o.winetricks.clone(),
            src,
            "winetricks.verbs",
        );
        set(&mut c.steam_launch, o.steam_launch, src, "steam.launch");
        set(&mut c.export_launch, o.export_launch, src, "export.launch");

        for (k, v) in &o.dxmt_conf {
            let e = src.eff(v.clone(), &format!("graphics.dxmt_conf.{k}"));
            set_keyed(&mut self.dxmt, k.clone(), e);
        }
        set_opt(
            &mut self.esync,
            o.esync_hint,
            src,
            "graphics.d3dmetal.esync_hint",
        );
        for (k, v) in &o.env {
            let setting = EnvSetting {
                key: k.clone(),
                value: v.value.clone(),
            };
            set_keyed(&mut self.env, k.clone(), src.eff(setting, &v.key));
        }
        for (name, mode) in &o.dll_overrides {
            let d = DllOverride {
                name: name.clone(),
                mode: *mode,
            };
            let e = src.eff(d, &format!("dll_overrides.{name}"));
            set_keyed(&mut self.dll, name.clone(), e);
        }
        for r in &o.registry {
            let op = &r.value;
            let k = (
                op.hive,
                op.key.to_ascii_lowercase(),
                op.value.to_ascii_lowercase(),
            );
            set_keyed(&mut self.registry, k, src.eff(op.clone(), &r.key));
        }
        for f in &o.files {
            let e = &f.value;
            let k = (
                e.path.to_ascii_lowercase(),
                e.section.clone(),
                e.key.clone(),
            );
            set_keyed(&mut self.files, k, src.eff(e.clone(), &f.key));
        }
        set_opt(&mut self.args, o.args.clone(), src, "launch.args");
        for (from, to) in &o.replace_exe {
            let e = src.eff(to.clone(), &format!("launch.replace_exe.{from}"));
            set_keyed(&mut self.replace_exe, from.clone(), e);
        }
        set_opt(
            &mut self.working_dir,
            o.working_dir.clone(),
            src,
            "launch.working_dir",
        );
        set_opt(
            &mut self.first_window,
            o.first_window_timeout,
            src,
            "launch.first_window_timeout_s",
        );
    }

    fn finish(mut self, facts: &Facts) -> EffectiveConfig {
        if let Some(top) = highest(self.dxmt.values()) {
            let value: String = self
                .dxmt
                .iter()
                .map(|(k, v)| format!("{k}={};", v.value))
                .collect();
            let e = Effective::new(
                EnvSetting {
                    key: "DXMT_CONFIG".into(),
                    value: Some(value),
                },
                top.layer.clone(),
                top.origin.clone(),
            );
            set_keyed(&mut self.env, "DXMT_CONFIG".to_owned(), e);
        }
        if let Some(e) = &self.esync
            && facts
                .renderer
                .as_ref()
                .is_some_and(|r| r.as_str() == D3DMETAL)
        {
            let setting = EnvSetting {
                key: "WINEESYNC".into(),
                value: e.value.then(|| "1".to_owned()),
            };
            let eff = Effective::new(setting, e.layer.clone(), e.origin.clone());
            set_keyed(&mut self.env, "WINEESYNC".to_owned(), eff);
        }
        let mut c = self.c;
        let launch_layers = self
            .args
            .iter()
            .map(|e| (&e.layer, &e.origin))
            .chain(self.replace_exe.values().map(|e| (&e.layer, &e.origin)))
            .chain(self.working_dir.iter().map(|e| (&e.layer, &e.origin)))
            .chain(self.first_window.iter().map(|e| (&e.layer, &e.origin)))
            .fold(None, |best: Option<(&Layer, &Origin)>, (l, o)| match best {
                Some((b, _)) if b.precedence_cmp(l) != Ordering::Less => best,
                _ => Some((l, o)),
            })
            .map(|(l, o)| (l.clone(), o.clone()));
        if let Some((layer, origin)) = launch_layers {
            let value = LaunchArgs {
                args: self
                    .args
                    .map_or_else(|| c.launch.value.args.clone(), |e| e.value),
                replace_exe: self
                    .replace_exe
                    .into_iter()
                    .map(|(k, e)| (k, e.value))
                    .collect(),
                working_dir: self.working_dir.map(|e| e.value),
                first_window_timeout: self.first_window.map(|e| e.value),
            };
            c.launch.layer_over(Effective::new(value, layer, origin));
        }
        c.env = self.env.into_values().collect();
        c.dll_overrides = self.dll.into_values().collect();
        c.registry = self.registry.into_values().collect();
        c.files = self.files.into_values().collect();
        c
    }
}
