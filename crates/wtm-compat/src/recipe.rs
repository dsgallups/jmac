//! Typed recipe files and the per-file checks: `global.toml`, engine profiles and recipes, parsed
//! from text into [`Parsed`] with every problem of the file reported.

use crate::overlay::Overlay;
use crate::problem::Problem;
use crate::schema::{self, OneOrMany, RangeRow};
use crate::vocab;
use wtm_model::{
    ArtifactId, ArtifactKind, Bitness, Digest, GfxApi, IssueFlag, LaneId, MacVersion, PeStamp,
    Rating, RendererId, TestRecord,
};

/// One file of the recipe set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    /// The path below the `recipes/` root, `/`-separated (`steam/588430.toml`). It decides the
    /// file's kind.
    pub rel: String,
    /// The name problems and origins carry (`recipes/steam/588430.toml` for the bundled set, or
    /// the path that was linted).
    pub display: String,
    pub text: String,
}

impl SourceFile {
    /// A bundled file: `display` is `recipes/<rel>`.
    pub fn bundled(rel: &str, text: &str) -> SourceFile {
        SourceFile {
            rel: rel.to_owned(),
            display: format!("recipes/{rel}"),
            text: text.to_owned(),
        }
    }
}

/// What a file is, from its place under `recipes/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileKind {
    Global,
    /// `engines/<engine>.toml`.
    Engine(String),
    /// `steam/<appid>.toml`.
    Steam(u32),
    /// `other/<slug>.toml`.
    Other(String),
}

/// The files a `recipes/` root may hold besides recipe files (dot files are ignored too).
pub const OTHER_ENTRIES: [&str; 1] = ["README.md"];

/// The kind of `rel`, or why it does not belong in `recipes/`.
pub fn file_kind(rel: &str) -> Result<FileKind, String> {
    let layout = "recipes/ holds global.toml, engines/<engine>.toml, steam/<appid>.toml and \
                  other/<slug>.toml";
    if rel == "global.toml" {
        return Ok(FileKind::Global);
    }
    let Some((dir, name)) = rel.split_once('/') else {
        return Err(format!("unexpected file `{rel}`: {layout}"));
    };
    let Some(stem) = name.strip_suffix(".toml").filter(|s| !s.contains('/')) else {
        return Err(format!("unexpected file `{rel}`: {layout}"));
    };
    match dir {
        "engines" if vocab::is_kebab(stem) => Ok(FileKind::Engine(stem.to_owned())),
        "steam" => match stem.parse::<u32>() {
            Ok(id) if id > 0 && id.to_string() == stem => Ok(FileKind::Steam(id)),
            _ => Err(format!(
                "`{rel}`: a Steam recipe is named steam/<appid>.toml"
            )),
        },
        "other" if vocab::is_kebab(stem) => Ok(FileKind::Other(stem.to_owned())),
        "engines" | "other" => Err(format!("`{rel}`: the file name is a kebab-case id")),
        _ => Err(format!("unexpected file `{rel}`: {layout}")),
    }
}

/// `recipes/global.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalLayer {
    pub file: String,
    pub body: Overlay,
}

/// An engine profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineProfile {
    pub engine: String,
    pub title: String,
    pub rev: u32,
    pub file: String,
    pub body: Overlay,
}

/// One game's recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    pub id: String,
    pub title: String,
    pub rev: u32,
    pub rating: Rating,
    pub file: String,
    pub matcher: Matcher,
    pub body: Overlay,
    pub variants: Vec<Variant>,
    pub known_issues: Vec<IssueFlag>,
    pub notes: Option<String>,
    pub tested: Vec<TestRecord>,
    pub sources: Sources,
    /// `draft = true` (U4): compiled in and linted, but never matched (`RecipeDb::find`), so it
    /// feeds no resolve layer and no launch until a run on macOS promotes it.
    pub draft: bool,
}

impl Recipe {
    /// `Layer::Recipe { id, rev }`.
    pub fn layer(&self) -> wtm_model::Layer {
        wtm_model::Layer::Recipe {
            id: self.id.clone(),
            rev: self.rev.to_string(),
        }
    }
}

/// `[sources]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sources {
    pub protondb: Option<String>,
    pub protonfixes: Option<String>,
    pub pcgamingwiki: Option<String>,
    pub notice: Option<String>,
}

/// One `[[variant]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    /// Its index in the file (`Layer::Variant(index)`).
    pub index: u16,
    pub when: When,
    pub body: Overlay,
}

/// An inclusive range with optional ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Range {
    pub min: Option<u32>,
    pub max: Option<u32>,
}

impl Range {
    pub fn contains(&self, n: u32) -> bool {
        self.min.is_none_or(|m| n >= m) && self.max.is_none_or(|m| n <= m)
    }
}

/// `[match]`, normalised: exe patterns lowercased with `/` separators.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Matcher {
    pub steam_appids: Vec<u32>,
    pub exe: Vec<String>,
    pub exe_sha256: Vec<Digest>,
    pub pe_stamp: Vec<PeStamp>,
    pub steam_buildid: Option<Range>,
    pub gog_ids: Vec<String>,
    pub epic_ids: Vec<String>,
    pub umu_id: Option<String>,
    pub steam_client: bool,
}

impl Matcher {
    /// Pinned to builds (`exe_sha256`, `pe_stamp` or `steam_buildid`).
    pub fn is_pinned(&self) -> bool {
        !self.exe_sha256.is_empty() || !self.pe_stamp.is_empty() || self.steam_buildid.is_some()
    }

    /// The store ids it names, as `GameId` spells them (`steam:588430`).
    pub fn store_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .steam_appids
            .iter()
            .map(|a| format!("steam:{a}"))
            .collect();
        v.extend(self.gog_ids.iter().map(|g| format!("gog:{g}")));
        v.extend(self.epic_ids.iter().map(|e| format!("epic:{e}")));
        v.extend(self.umu_id.iter().map(|u| format!("umu:{u}")));
        v
    }
}

/// `when = { … }` of a variant. `None` = no condition on that fact.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct When {
    pub renderer: Option<Vec<RendererId>>,
    pub lane: Option<Vec<LaneId>>,
    pub runtime: Option<Vec<ArtifactId>>,
    pub api: Option<Vec<GfxApi>>,
    pub bitness: Option<Bitness>,
    pub macos: Option<(Option<MacVersion>, Option<MacVersion>)>,
    pub steam_buildid: Option<Range>,
    pub exe_sha256: Option<Vec<Digest>>,
    pub export: Option<bool>,
}

impl When {
    pub fn is_empty(&self) -> bool {
        self == &When::default()
    }

    /// Conditions on facts the planner derives from routing settings (the chosen renderer, lane,
    /// runtime and API): a variant with one of them may not set routing itself.
    pub fn depends_on_routing(&self) -> bool {
        self.renderer.is_some()
            || self.lane.is_some()
            || self.runtime.is_some()
            || self.api.is_some()
    }
}

/// A parsed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Global(GlobalLayer),
    Engine(EngineProfile),
    Recipe(Box<Recipe>),
}

/// The message of a TOML error, on one line, with its position.
fn toml_error(text: &str, e: &toml::de::Error) -> String {
    let msg = e.message().trim().replace('\n', " ");
    match e.span() {
        Some(span) => {
            let before = text.get(..span.start).unwrap_or("");
            let line = before.matches('\n').count() + 1;
            let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
            format!("line {line}, column {column}: {msg}")
        }
        None => msg,
    }
}

/// Collects a file's problems.
struct Sink<'a> {
    file: &'a str,
    out: &'a mut Vec<Problem>,
}

impl Sink<'_> {
    fn error(&mut self, msg: impl Into<String>) {
        self.out.push(Problem::error(self.file, msg));
    }

    fn warning(&mut self, msg: impl Into<String>) {
        self.out.push(Problem::warning(self.file, msg));
    }

    /// The overlay of a settings block; `prefix` is `""` or `variant[i].`.
    fn overlay(&mut self, s: &schema::Settings, prefix: &str) -> Overlay {
        let mut msgs = Vec::new();
        let o = Overlay::from_settings(s, &mut msgs);
        for m in msgs {
            self.error(format!("{prefix}{m}"));
        }
        o
    }

    fn header(&mut self, schema: u32, license: &str) {
        if schema != schema::SCHEMA {
            self.error(format!(
                "schema = {schema}; this build reads schema {}",
                schema::SCHEMA
            ));
        }
        if license != schema::LICENSE {
            self.error(format!(
                "license = \"{license}\"; recipe files are \"{}\"",
                schema::LICENSE
            ));
        }
    }
}

/// Parses one file and runs the checks that need only that file. Returns `None` when the file is
/// not valid TOML of its kind; a file with other errors is still returned, so lint can check it
/// against the catalog too (a recipe set with any error is never loaded: `RecipeDb`).
pub fn parse_file(f: &SourceFile, out: &mut Vec<Problem>) -> Option<Parsed> {
    let mut sink = Sink {
        file: &f.display,
        out,
    };
    let kind = match file_kind(&f.rel) {
        Ok(k) => k,
        Err(e) => {
            sink.error(e);
            return None;
        }
    };
    let parsed = match kind {
        FileKind::Global => {
            let raw: schema::GlobalFile = match toml::from_str(&f.text) {
                Ok(r) => r,
                Err(e) => {
                    sink.error(toml_error(&f.text, &e));
                    return None;
                }
            };
            sink.header(raw.schema, &raw.license);
            let body = sink.overlay(&raw.settings(), "");
            if !body.chains.is_empty() {
                sink.error(
                    "graphics.<api>: global.toml sets no renderer chain (the Global chain is \
                     catalog/selection.toml)",
                );
            }
            if body.runtime_pin.is_some() {
                sink.error("runtime.pin: global.toml pins no runtime");
            }
            Parsed::Global(GlobalLayer {
                file: f.display.clone(),
                body,
            })
        }
        FileKind::Engine(stem) => {
            let raw: schema::EngineFile = match toml::from_str(&f.text) {
                Ok(r) => r,
                Err(e) => {
                    sink.error(toml_error(&f.text, &e));
                    return None;
                }
            };
            sink.header(raw.schema, &raw.license);
            if raw.engine != stem {
                sink.error(format!(
                    "engine = \"{}\" differs from the file name `{stem}`",
                    raw.engine
                ));
            }
            if !vocab::KNOWN_ENGINES.contains(&raw.engine.as_str()) {
                sink.warning(format!(
                    "engine `{}` is not one the scan reports ({}), so this profile never matches",
                    raw.engine,
                    vocab::KNOWN_ENGINES.join(", ")
                ));
            }
            title_rev(&mut sink, &raw.title, raw.rev);
            let body = sink.overlay(&raw.settings(), "");
            if body.runtime_pin.is_some() {
                sink.error("runtime.pin: an engine profile pins no runtime");
            }
            Parsed::Engine(EngineProfile {
                engine: raw.engine,
                title: raw.title,
                rev: raw.rev,
                file: f.display.clone(),
                body,
            })
        }
        FileKind::Steam(_) | FileKind::Other(_) => {
            let raw: schema::RecipeFile = match toml::from_str(&f.text) {
                Ok(r) => r,
                Err(e) => {
                    sink.error(toml_error(&f.text, &e));
                    return None;
                }
            };
            Parsed::Recipe(Box::new(recipe(&mut sink, &kind, raw, &f.display)))
        }
    };
    Some(parsed)
}

fn title_rev(sink: &mut Sink<'_>, title: &str, rev: u32) {
    if title.trim().is_empty() {
        sink.error("title is empty");
    }
    if rev == 0 {
        sink.error("rev starts at 1 and is bumped on every behavioural change");
    }
}

fn rating(s: &str) -> Option<Rating> {
    Some(match s {
        "platinum" => Rating::Platinum,
        "gold" => Rating::Gold,
        "silver" => Rating::Silver,
        "bronze" => Rating::Bronze,
        "borked" => Rating::Borked,
        "untested" => Rating::Untested,
        _ => return None,
    })
}

const RATINGS: &str = "platinum | gold | silver | bronze | borked | untested";

fn recipe(sink: &mut Sink<'_>, kind: &FileKind, raw: schema::RecipeFile, file: &str) -> Recipe {
    sink.header(raw.schema, &raw.license);
    if !vocab::is_kebab(&raw.id) {
        sink.error(format!("id `{}` is not kebab-case", raw.id));
    }
    title_rev(sink, &raw.title, raw.rev);
    let matcher = matcher(sink, &raw.matcher);
    match kind {
        FileKind::Steam(appid) if !matcher.steam_appids.contains(appid) => sink.error(format!(
            "match.steam_appids does not contain {appid}, the appid in the file name"
        )),
        FileKind::Other(slug) if *slug != raw.id => sink.error(format!(
            "id `{}` differs from the file name `{slug}`",
            raw.id
        )),
        _ => {}
    }
    let rating_value = match raw.rating.as_deref() {
        None => Rating::Untested,
        Some(s) => rating(s).unwrap_or_else(|| {
            sink.error(format!("rating `{s}` is not one of {RATINGS}"));
            Rating::Untested
        }),
    };
    let body = sink.overlay(&raw.settings(), "");
    let mut variants = Vec::new();
    for (i, v) in raw.variant.iter().enumerate() {
        let prefix = format!("variant[{i}].");
        let Ok(index) = u16::try_from(i) else {
            sink.error("more than 65535 variants");
            break;
        };
        let when = when(sink, &v.when, &prefix);
        let vbody = sink.overlay(&v.settings(), &prefix);
        if when.is_empty() {
            sink.error(format!(
                "{prefix}when: a variant needs a condition (unconditional settings belong in the \
                 recipe itself)"
            ));
        }
        if when.depends_on_routing() && vbody.sets_routing() {
            sink.error(format!(
                "{prefix}: a variant conditioned on the renderer, lane, runtime or API may not \
                 set chains, api_switch, vulkan_driver, experimental_ok, the lane or a pin (the \
                 planner picks those from them)"
            ));
        }
        if vbody.is_empty() {
            sink.warning(format!("{prefix}: the variant sets nothing"));
        }
        variants.push(Variant {
            index,
            when,
            body: vbody,
        });
    }
    let mut known_issues = Vec::new();
    let mut notes = None;
    if let Some(k) = &raw.known_issues {
        for f in &k.flags {
            if !vocab::is_issue_flag(f) {
                sink.error(format!(
                    "known_issues.flags: `{f}` is not in the vocabulary ({}, or {}<launcher id>)",
                    vocab::ISSUE_FLAGS.join(", "),
                    vocab::NEEDS_LAUNCHER
                ));
                continue;
            }
            match IssueFlag::new(f.as_str()) {
                Ok(flag) if known_issues.contains(&flag) => {
                    sink.warning(format!("known_issues.flags: `{f}` is listed twice"))
                }
                Ok(flag) => known_issues.push(flag),
                Err(e) => sink.error(format!("known_issues.flags: {e}")),
            }
        }
        notes = k.notes.clone();
    }
    known_issues.sort();
    let mut tested = Vec::new();
    for (i, t) in raw.tested.iter().enumerate() {
        if let Some(rec) = tested_row(sink, t, i) {
            tested.push(rec);
        }
    }
    if tested.is_empty() && rating_value != Rating::Untested {
        sink.warning(format!(
            "rating = \"{}\" without a [[tested]] row (the badge reads \"Untested on this build\")",
            rating_value.key()
        ));
    }
    if raw.draft {
        // U4 (2026-11-09): an imported recipe ships as a draft that changes nothing until a run
        // on macOS tests it; that run's `[[tested]]` row is what promotes it.
        if !raw.tested.is_empty() {
            sink.error(
                "draft = true with a [[tested]] row: a tested recipe is no draft (delete the \
                 `draft` line)",
            );
        }
        if rating_value != Rating::Untested {
            sink.error("draft = true needs rating = \"untested\"");
        }
        if matcher.steam_client {
            sink.error("the Steam client's recipe is never a draft");
        }
    }
    let sources = raw.sources.clone().unwrap_or_default();
    if let (Some(url), Some(appid)) = (&sources.protondb, matcher.steam_appids.first())
        && *url != format!("https://www.protondb.com/app/{appid}")
    {
        sink.warning(format!(
            "sources.protondb is not https://www.protondb.com/app/{appid}"
        ));
    }
    Recipe {
        id: raw.id,
        title: raw.title,
        rev: raw.rev,
        rating: rating_value,
        file: file.to_owned(),
        matcher,
        body,
        variants,
        known_issues,
        notes,
        tested,
        sources: Sources {
            protondb: sources.protondb,
            protonfixes: sources.protonfixes,
            pcgamingwiki: sources.pcgamingwiki,
            notice: sources.notice,
        },
        draft: raw.draft,
    }
}

fn range(sink: &mut Sink<'_>, r: &RangeRow, at: &str) -> Range {
    if let (Some(a), Some(b)) = (r.min, r.max)
        && a > b
    {
        sink.error(format!("{at}: min {a} is above max {b}"));
    }
    Range {
        min: r.min,
        max: r.max,
    }
}

fn digests(sink: &mut Sink<'_>, list: &[String], at: &str) -> Vec<Digest> {
    let mut out = Vec::new();
    for s in list {
        match Digest::parse_hex(s) {
            Ok(d) => out.push(d),
            Err(e) => sink.error(format!("{at}: {e}")),
        }
    }
    out
}

/// An exe pattern: lowercased, `/`-separated, relative, without `..`, ending in `.exe`.
pub fn exe_pattern(s: &str) -> Option<String> {
    let p = s.replace('\\', "/").to_ascii_lowercase();
    let ok = p.ends_with(".exe")
        && !p.starts_with('/')
        && !p.as_bytes().get(1).is_some_and(|c| *c == b':')
        && p.split('/').all(|c| !c.is_empty() && c != "..");
    ok.then_some(p)
}

fn matcher(sink: &mut Sink<'_>, m: &schema::MatchSection) -> Matcher {
    let mut out = Matcher {
        steam_appids: m.steam_appids.clone(),
        steam_client: m.steam_client,
        ..Matcher::default()
    };
    if m.steam_appids.contains(&0) {
        sink.error("match.steam_appids: 0 is not an appid");
    }
    for e in &m.exe {
        match exe_pattern(e) {
            Some(p) => out.exe.push(p),
            None => sink.error(format!(
                "match.exe: `{e}` is not an `.exe` path relative to the install dir"
            )),
        }
    }
    out.exe_sha256 = digests(sink, &m.exe_sha256, "match.exe_sha256");
    out.pe_stamp = m
        .pe_stamp
        .iter()
        .map(|p| PeStamp {
            time_date_stamp: p.time_date_stamp,
            size_of_image: p.size_of_image,
        })
        .collect();
    out.steam_buildid = m
        .steam_buildid
        .as_ref()
        .map(|r| range(sink, r, "match.steam_buildid"));
    let id_ok = |s: &String| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
    };
    for (list, at) in [
        (&m.gog_ids, "match.gog_ids"),
        (&m.epic_ids, "match.epic_ids"),
    ] {
        for id in list {
            if !id_ok(id) {
                sink.error(format!("{at}: `{id}` is not a store id"));
            }
        }
    }
    out.gog_ids = m.gog_ids.clone();
    out.epic_ids = m.epic_ids.clone();
    if let Some(u) = &m.umu_id {
        if id_ok(u) {
            out.umu_id = Some(u.clone());
        } else {
            sink.error(format!("match.umu_id: `{u}` is not a store id"));
        }
    }
    let identity = !out.steam_appids.is_empty()
        || !out.exe.is_empty()
        || !out.gog_ids.is_empty()
        || !out.epic_ids.is_empty()
        || out.umu_id.is_some();
    if out.steam_client && (identity || out.is_pinned()) {
        sink.error("match.steam_client: the Steam client's recipe names no game");
    } else if !out.steam_client && !identity {
        sink.error("match: name at least one of steam_appids, exe, gog_ids, epic_ids or umu_id");
    }
    out
}

fn list<T>(
    sink: &mut Sink<'_>,
    v: &Option<OneOrMany>,
    at: &str,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Option<Vec<T>> {
    let items = v.as_ref()?.items();
    if items.is_empty() {
        sink.error(format!("{at}: an empty list never matches"));
    }
    let mut out = Vec::new();
    for i in items {
        match parse(&i) {
            Ok(x) => out.push(x),
            Err(e) => sink.error(format!("{at}: {e}")),
        }
    }
    Some(out)
}

fn mac(sink: &mut Sink<'_>, v: &Option<String>, at: &str) -> Option<MacVersion> {
    let s = v.as_ref()?;
    match s.parse::<MacVersion>() {
        Ok(m) => Some(m),
        Err(e) => {
            sink.error(format!("{at}: {e}"));
            None
        }
    }
}

fn when(sink: &mut Sink<'_>, w: &schema::WhenSection, prefix: &str) -> When {
    let at = |k: &str| format!("{prefix}when.{k}");
    When {
        renderer: list(sink, &w.renderer, &at("renderer"), |s| {
            RendererId::new(s).map_err(|e| e.to_string())
        }),
        lane: list(sink, &w.lane, &at("lane"), |s| {
            LaneId::new(s).map_err(|e| e.to_string())
        }),
        runtime: list(
            sink,
            &w.runtime,
            &at("runtime"),
            |s| match ArtifactId::new(s) {
                Ok(id) if id.kind() == ArtifactKind::Runtime => Ok(id),
                Ok(_) => Err(format!("`{s}` is not a runtime")),
                Err(e) => Err(e.to_string()),
            },
        ),
        api: list(sink, &w.api, &at("api"), |s| {
            GfxApi::ALL
                .into_iter()
                .find(|a| a.as_str() == s)
                .ok_or_else(|| format!("`{s}` is not a graphics API"))
        }),
        bitness: w.bitness.as_ref().and_then(|b| match b.as_str() {
            "x86" => Some(Bitness::X86),
            "x64" => Some(Bitness::X64),
            _ => {
                sink.error(format!("{}: `{b}` is not x86 | x64", at("bitness")));
                None
            }
        }),
        macos: w.macos.as_ref().map(|r| {
            let min = mac(sink, &r.min, &at("macos.min"));
            let max = mac(sink, &r.max, &at("macos.max"));
            if let (Some(a), Some(b)) = (min, max)
                && a > b
            {
                sink.error(format!("{}: min is above max", at("macos")));
            }
            (min, max)
        }),
        steam_buildid: w
            .steam_buildid
            .as_ref()
            .map(|r| range(sink, r, &at("steam_buildid"))),
        exe_sha256: w
            .exe_sha256
            .as_ref()
            .map(|l| digests(sink, l, &at("exe_sha256"))),
        export: w.export,
    }
}

fn tested_row(sink: &mut Sink<'_>, t: &schema::TestedRow, i: usize) -> Option<TestRecord> {
    let at = format!("tested[{i}]");
    let date = t.date.text();
    let d = date.as_bytes();
    let date_ok = d.len() == 10
        && d[4] == b'-'
        && d[7] == b'-'
        && d.iter()
            .enumerate()
            .all(|(j, c)| j == 4 || j == 7 || c.is_ascii_digit());
    let mut ok = true;
    if !date_ok {
        sink.error(format!("{at}.date: `{date}` is not YYYY-MM-DD"));
        ok = false;
    }
    let r = match rating(&t.rating) {
        Some(Rating::Untested) => {
            sink.error(format!(
                "{at}.rating: a [[tested]] row records a verdict, not `untested`"
            ));
            ok = false;
            Rating::Untested
        }
        Some(r) => r,
        None => {
            sink.error(format!(
                "{at}.rating: `{}` is not one of {RATINGS}",
                t.rating
            ));
            ok = false;
            Rating::Untested
        }
    };
    if t.macos.parse::<MacVersion>().is_err() {
        sink.error(format!("{at}.macos: `{}` is not a macOS version", t.macos));
        ok = false;
    }
    for (k, v) in [
        ("wintomac", &t.wintomac),
        ("wine", &t.wine),
        ("backend", &t.backend),
        ("hw", &t.hw),
    ] {
        if v.trim().is_empty() {
            sink.error(format!("{at}.{k} is empty"));
            ok = false;
        }
    }
    ok.then(|| TestRecord {
        date,
        wintomac: t.wintomac.clone(),
        wine: t.wine.clone(),
        backend: t.backend.clone(),
        macos: t.macos.clone(),
        hw: t.hw.clone(),
        rating: r,
        fps_median: t.fps_median,
        fps_p1_low: t.fps_p1_low,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(rel: &str, text: &str) -> (Option<Parsed>, Vec<Problem>) {
        let mut out = Vec::new();
        let p = parse_file(&SourceFile::bundled(rel, text), &mut out);
        (p, out)
    }

    const MINIMAL: &str = r#"
        schema = 1
        id = "fallout-shelter"
        title = "Fallout Shelter"
        license = "CC0-1.0"
        rev = 1
        [match]
        steam_appids = [588430]
    "#;

    #[test]
    fn file_kinds() {
        assert_eq!(file_kind("global.toml"), Ok(FileKind::Global));
        assert_eq!(file_kind("steam/588430.toml"), Ok(FileKind::Steam(588430)));
        assert_eq!(
            file_kind("engines/unity.toml"),
            Ok(FileKind::Engine("unity".into()))
        );
        assert_eq!(
            file_kind("other/steam-client.toml"),
            Ok(FileKind::Other("steam-client".into()))
        );
        for bad in [
            "steam/0588430.toml",
            "steam/x.toml",
            "other/Foo.toml",
            "foo.toml",
            "steam/a/b.toml",
            "lanes/cx.toml",
        ] {
            assert!(file_kind(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_minimal_recipe_parses() {
        let (p, problems) = parse("steam/588430.toml", MINIMAL);
        assert!(problems.is_empty(), "{problems:?}");
        let Some(Parsed::Recipe(r)) = p else {
            panic!("not a recipe")
        };
        assert_eq!(r.rating, Rating::Untested);
        assert_eq!(r.layer().key(), "recipe:fallout-shelter@1");
        assert!(r.body.is_empty());
    }

    #[test]
    fn unknown_fields_are_rejected_with_their_line() {
        let (p, problems) = parse(
            "steam/588430.toml",
            &format!("{MINIMAL}\n[graphics]\nprefer = [\"dxmt-0.80\"]\n"),
        );
        assert!(p.is_none());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].message.contains("prefer"), "{problems:?}");
        assert!(problems[0].message.starts_with("line 11"), "{problems:?}");
        assert!(!problems[0].message.contains('\n'));
    }

    #[test]
    fn the_file_name_and_the_contents_agree() {
        let (_, problems) = parse("steam/630.toml", MINIMAL);
        assert!(problems[0].message.contains("630"), "{problems:?}");
        let (_, problems) = parse("other/shelter.toml", MINIMAL);
        assert!(problems[0].message.contains("shelter"), "{problems:?}");
    }

    #[test]
    fn variants_tested_rows_and_flags() {
        let text = r#"
            schema = 1
            id = "fallout-shelter"
            title = "Fallout Shelter"
            license = "CC0-1.0"
            rev = 1
            rating = "gold"
            [match]
            steam_appids = [588430]
            [known_issues]
            flags = ["shader-stutter", "needs-launcher:ea-app", "works-great"]
            [[variant]]
            when = { renderer = "dxvk-macos-1.10.3" }
            env = { DXVK_HUD = "compiler" }
            [[variant]]
            when = { renderer = ["dxmt-0.80"] }
            graphics = { d3d11 = ["dxmt-0.80"] }
            [[variant]]
            when = {}
            env = { A = "1" }
            [[tested]]
            date = 2026-10-30
            wintomac = "0.1.0"
            wine = "sikarugir-11.0_1"
            backend = "dxmt-0.80"
            macos = "26.6"
            hw = "M4 Max"
            rating = "untested"
        "#;
        let (_, problems) = parse("steam/588430.toml", text);
        let msgs: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
        let joined = msgs.join("\n");
        assert!(
            joined.contains("`works-great` is not in the vocabulary"),
            "{joined}"
        );
        assert!(
            joined.contains("variant[1].: a variant conditioned"),
            "{joined}"
        );
        assert!(
            joined.contains("variant[2].when: a variant needs a condition"),
            "{joined}"
        );
        assert!(joined.contains("tested[0].rating"), "{joined}");
    }

    #[test]
    fn steam_client_recipe_names_no_game() {
        let text = r#"
            schema = 1
            id = "steam-client"
            title = "Steam (Windows)"
            license = "CC0-1.0"
            rev = 1
            [match]
            steam_client = true
            steam_appids = [7]
        "#;
        let (_, problems) = parse("other/steam-client.toml", text);
        assert!(
            problems[0].message.contains("names no game"),
            "{problems:?}"
        );
    }

    #[test]
    fn global_sets_no_chain() {
        let text = "schema = 1\nlicense = \"CC0-1.0\"\n[graphics]\nd3d9 = [\"wined3d-vk\"]\n";
        let (_, problems) = parse("global.toml", text);
        assert!(
            problems[0].message.contains("selection.toml"),
            "{problems:?}"
        );
    }
}
