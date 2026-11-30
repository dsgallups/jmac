//! `recipe lint`: every per-file check ([`crate::recipe::parse_file`]), the checks across files,
//! and, given the catalog, the checks against it (renderer, runtime, lane and launcher ids; the
//! Steam client's flags) and, for a whole root, the checks on the Compat team's own catalog file,
//! `catalog/redists.toml` ([`crate::redists::check`]). `build.rs` runs it without the catalog,
//! `cargo xtask recipes lint` and `wintomac recipe lint` with it.

use crate::overlay::Overlay;
use crate::problem::Problem;
use crate::recipe::{Parsed, Recipe, SourceFile, Variant, parse_file};
use std::collections::BTreeMap;
use wtm_model::catalog::Catalog;
use wtm_model::{GfxApi, RendererKind, Tier};

/// What a lint run found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LintReport {
    /// Files checked.
    pub files: u32,
    /// Sorted by file, then level (errors first), then message.
    pub problems: Vec<Problem>,
    /// The files that parsed without an error.
    pub parsed: Vec<Parsed>,
}

impl LintReport {
    pub fn errors(&self) -> usize {
        self.problems.iter().filter(|p| p.is_error()).count()
    }

    pub fn warnings(&self) -> usize {
        self.problems.len() - self.errors()
    }
}

/// How much of `recipes/` the files are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// A whole `recipes/` root: `global.toml` and the Steam client's recipe must be there.
    Root,
    /// Some files (a single file, or one directory of it).
    Part,
}

/// How problems name the winetricks catalog file.
pub const WINETRICKS_FILE: &str = "catalog/winetricks.toml";

/// Lints `files`; with `catalog`, also against the catalog.
pub fn lint(files: &[SourceFile], catalog: Option<&Catalog>, scope: Scope) -> LintReport {
    let mut problems = Vec::new();
    let mut parsed = Vec::new();
    let mut by_file: Vec<(&SourceFile, Parsed)> = Vec::new();
    for f in files {
        if let Some(p) = parse_file(f, &mut problems) {
            by_file.push((f, p.clone()));
            parsed.push(p);
        }
    }
    let present = |rel: &str| files.iter().any(|f| f.rel == rel);
    let present = Present {
        global: present("global.toml"),
        steam_client: present("other/steam-client.toml"),
        root: root_display(files),
    };
    across(&by_file, scope, &present, &mut problems);
    if let Some(cat) = catalog {
        for (f, p) in &by_file {
            against_catalog(&f.display, p, cat, &mut problems);
        }
        if scope == Scope::Root {
            problems.extend(crate::redists::check(&cat.redists));
            problems.extend(
                crate::winetricks::check_catalog(cat)
                    .into_iter()
                    .map(|m| Problem::error(WINETRICKS_FILE, m)),
            );
            // The dependencies stage runs a redistributable's verb on its own: only one that has
            // run on macOS (catalog validation already requires it to be listed).
            for r in &cat.redists.redists {
                if let Some(v) = &r.winetricks
                    && cat.winetricks.verb(v).is_some_and(|w| !w.macos_tested)
                {
                    problems.push(Problem::error(
                        crate::redists::FILE,
                        format!(
                            "redist `{}`: winetricks `{v}` has not run on macOS yet \
                             (catalog/winetricks.toml macos_tested = false)",
                            r.id
                        ),
                    ));
                }
            }
        }
    }
    problems.sort();
    problems.dedup();
    LintReport {
        files: u32::try_from(files.len()).unwrap_or(u32::MAX),
        problems,
        parsed,
    }
}

/// Which required files exist, parsed or not (a file that fails to parse is reported once), and
/// how the root is displayed.
struct Present {
    global: bool,
    steam_client: bool,
    /// `recipes/`, or the linted directory with a trailing `/`.
    root: String,
}

/// The displayed root of `files`: a file's display name without its `rel` (`recipes/` for the
/// bundled set, `/path/to/dir/` for a linted directory).
fn root_display(files: &[SourceFile]) -> String {
    files
        .iter()
        .find_map(|f| f.display.strip_suffix(&f.rel).map(str::to_owned))
        .unwrap_or_else(|| "recipes/".to_owned())
}

fn across(
    files: &[(&SourceFile, Parsed)],
    scope: Scope,
    present: &Present,
    out: &mut Vec<Problem>,
) {
    let recipes: Vec<&Recipe> = files
        .iter()
        .filter_map(|(_, p)| match p {
            Parsed::Recipe(r) => Some(r.as_ref()),
            _ => None,
        })
        .collect();
    let mut ids: BTreeMap<&str, &str> = BTreeMap::new();
    for r in &recipes {
        if let Some(first) = ids.insert(&r.id, &r.file) {
            out.push(Problem::error(
                &r.file,
                format!("id `{}` is also used by {first}", r.id),
            ));
        }
    }
    let clients: Vec<&&Recipe> = recipes.iter().filter(|r| r.matcher.steam_client).collect();
    if clients.len() > 1 {
        for r in &clients[1..] {
            out.push(Problem::error(
                &r.file,
                format!(
                    "a second Steam client recipe (the first is {})",
                    clients[0].file
                ),
            ));
        }
    }
    // Two unpinned recipes for the same store id: neither would be the obvious match.
    let mut claims: BTreeMap<String, &Recipe> = BTreeMap::new();
    let mut exes: BTreeMap<&str, &Recipe> = BTreeMap::new();
    for r in &recipes {
        if r.matcher.is_pinned() {
            continue;
        }
        for id in r.matcher.store_ids() {
            if let Some(other) = claims.insert(id.clone(), r) {
                out.push(Problem::error(
                    &r.file,
                    format!(
                        "`{id}` is also claimed by {} without a build pin (pin one with \
                         exe_sha256, pe_stamp or steam_buildid)",
                        other.file
                    ),
                ));
            }
        }
        if r.matcher.store_ids().is_empty() {
            for e in &r.matcher.exe {
                if let Some(other) = exes.insert(e, r) {
                    out.push(Problem::warning(
                        &r.file,
                        format!(
                            "exe `{e}` also matches {} (the lower id wins); add a store id or a pin",
                            other.file
                        ),
                    ));
                }
            }
        }
    }
    if scope == Scope::Root {
        if !present.global {
            out.push(Problem::error(
                &format!("{}global.toml", present.root),
                "missing: the Global layer",
            ));
        }
        if clients.is_empty() && !present.steam_client {
            out.push(Problem::error(
                &format!("{}other/steam-client.toml", present.root),
                "missing: the Steam client's recipe (`match.steam_client = true`)",
            ));
        }
    }
}

fn against_catalog(file: &str, p: &Parsed, cat: &Catalog, out: &mut Vec<Problem>) {
    match p {
        Parsed::Global(g) => overlay(file, "", &g.body, false, cat, out),
        Parsed::Engine(e) => overlay(file, "", &e.body, false, cat, out),
        Parsed::Recipe(r) => {
            overlay(file, "", &r.body, r.draft, cat, out);
            for v in &r.variants {
                variant(file, v, r.draft, cat, out);
            }
            for f in &r.known_issues {
                if let Some(name) = f.as_str().strip_prefix(crate::vocab::NEEDS_LAUNCHER)
                    && !cat.launchers.launchers.iter().any(|l| l.id == name)
                {
                    out.push(Problem::error(
                        file,
                        format!(
                            "known_issues.flags: `{f}` names no launcher of catalog/launchers.toml"
                        ),
                    ));
                }
            }
            for (i, t) in r.tested.iter().enumerate() {
                if !tested_backend_known(cat, &t.backend) {
                    out.push(Problem::warning(
                        file,
                        format!(
                            "tested[{i}].backend `{}` is not a catalog renderer id",
                            t.backend
                        ),
                    ));
                }
                if !cat.runtimes.runtimes.iter().any(|x| x.id.name() == t.wine) {
                    out.push(Problem::warning(
                        file,
                        format!(
                            "tested[{i}].wine `{}` is not a catalog runtime (`sikarugir-11.0_1`)",
                            t.wine
                        ),
                    ));
                }
            }
            if r.matcher.steam_client {
                steam_client(file, r, cat, out);
            }
        }
    }
}

/// A `[[tested]]` row records the build it ran on, so a renderer the catalog has since moved to
/// another version (`winemetalgl-3.7.0` after the 3.9.0 bump) is history, not a typo: the row then
/// reads "Untested on this build" (§14 "Staleness"). A name of no catalog renderer family, or one
/// without a version, is still a warning.
fn tested_backend_known(cat: &Catalog, backend: &str) -> bool {
    let ids = || cat.renderers.renderers.iter().map(|x| x.id.as_str());
    ids().any(|id| id == backend)
        || renderer_family(backend).is_some_and(|f| ids().any(|id| renderer_family(id) == Some(f)))
}

/// A versioned renderer id's family: `winemetalgl-3.7.0` → `winemetalgl`,
/// `dxvk-macos-1.10.3-native` → `dxvk-macos`; `None` without a version (`wined3d-gl`, `dxvk`).
fn renderer_family(id: &str) -> Option<&str> {
    id.match_indices('-')
        .find(|(i, _)| id[i + 1..].starts_with(|c: char| c.is_ascii_digit()))
        .map(|(i, _)| &id[..i])
        .filter(|f| !f.is_empty())
}

fn variant(file: &str, v: &Variant, draft: bool, cat: &Catalog, out: &mut Vec<Problem>) {
    let prefix = format!("variant[{}].", v.index);
    overlay(file, &prefix, &v.body, draft, cat, out);
    for r in v.when.renderer.iter().flatten() {
        if !cat.renderers.renderers.iter().any(|x| &x.id == r) {
            out.push(Problem::error(
                file,
                format!("{prefix}when.renderer: `{r}` is not a catalog renderer"),
            ));
        }
    }
    for l in v.when.lane.iter().flatten() {
        if !cat.runtimes.runtimes.iter().any(|x| &x.lane == l) {
            out.push(Problem::error(
                file,
                format!("{prefix}when.lane: no catalog runtime is on lane `{l}`"),
            ));
        }
    }
    for id in v.when.runtime.iter().flatten() {
        if !cat.runtimes.runtimes.iter().any(|x| &x.id == id) {
            out.push(Problem::error(
                file,
                format!("{prefix}when.runtime: `{id}` is not a catalog runtime"),
            ));
        }
    }
}

/// The engine-switch target of `api`'s selection row (D3D12 → D3D11), if any.
fn switch_target(cat: &Catalog, api: GfxApi) -> Option<GfxApi> {
    cat.selection
        .rows
        .iter()
        .filter(|r| r.api == api)
        .find_map(|r| {
            r.chain.iter().find_map(|s| match s {
                wtm_model::catalog::ChainStep::EngineSwitch { to } => Some(*to),
                _ => None,
            })
        })
}

/// `draft`: the layer is an imported draft's (U4), which may name an allowlisted winetricks verb
/// that has not run on macOS yet, since a draft changes nothing.
fn overlay(
    file: &str,
    prefix: &str,
    o: &Overlay,
    draft: bool,
    cat: &Catalog,
    out: &mut Vec<Problem>,
) {
    let err =
        |out: &mut Vec<Problem>, m: String| out.push(Problem::error(file, format!("{prefix}{m}")));
    for v in o.winetricks.iter().flatten() {
        match cat.winetricks.verb(v) {
            None => err(
                out,
                format!("winetricks.verbs: `{v}` is not in catalog/winetricks.toml"),
            ),
            Some(w) if !w.macos_tested && !draft => err(
                out,
                format!(
                    "winetricks.verbs: `{v}` has not run on macOS yet (catalog/winetricks.toml \
                     macos_tested = false); only a draft may name it"
                ),
            ),
            Some(_) => {}
        }
    }
    for (api, chain) in &o.chains {
        let key = format!("graphics.{}", api.as_str());
        for id in chain {
            let Some(r) = cat.renderers.renderers.iter().find(|x| &x.id == id) else {
                err(out, format!("{key}: `{id}` is not a catalog renderer"));
                continue;
            };
            if r.kind == RendererKind::VulkanDriver {
                err(
                    out,
                    format!(
                        "{key}: `{id}` is a Vulkan driver, never a chain step (use \
                         graphics.vulkan_driver)"
                    ),
                );
                continue;
            }
            let switched = switch_target(cat, *api).is_some_and(|t| r.apis.contains(&t));
            if !r.apis.contains(api) && !switched {
                err(
                    out,
                    format!("{key}: `{id}` does not render {}", api.as_str()),
                );
            }
            if r.tier == Tier::Experimental && o.experimental_ok != Some(true) {
                out.push(Problem::warning(
                    file,
                    format!(
                        "{prefix}{key}: `{id}` is experimental; it is skipped unless \
                         graphics.experimental_ok is set"
                    ),
                ));
            }
        }
    }
    if let Some(pin) = &o.runtime_pin
        && !cat.runtimes.runtimes.iter().any(|x| &x.id == pin)
    {
        err(
            out,
            format!("runtime.pin: `{pin}` is not a catalog runtime"),
        );
    }
    if let Some(lane) = &o.lane
        && !cat.runtimes.runtimes.iter().any(|x| &x.lane == lane)
    {
        err(
            out,
            format!("runtime.lane: no catalog runtime is on lane `{lane}`"),
        );
    }
    if o.sync == Some(wtm_model::SyncMode::Msync)
        && let Some(lane) = &o.lane
        && !cat
            .runtimes
            .runtimes
            .iter()
            .any(|x| &x.lane == lane && x.caps.msync)
    {
        err(
            out,
            format!("runtime.sync: no runtime on lane `{lane}` has msync"),
        );
    }
}

/// The Steam client's recipe carries the catalog's CEF flags and environment (§12.2 step 9).
fn steam_client(file: &str, r: &Recipe, cat: &Catalog, out: &mut Vec<Problem>) {
    let client = &cat.steam.client;
    let args = r.body.args.clone().unwrap_or_default();
    for flag in &client.cef_flags {
        if !args.contains(flag) {
            out.push(Problem::warning(
                file,
                format!("launch.args lacks `{flag}` (catalog/steam.toml client.cef_flags)"),
            ));
        }
    }
    for (k, v) in &client.env {
        let have = r.body.env.get(k).and_then(|e| e.value.as_deref());
        if have != Some(v.as_str()) {
            out.push(Problem::warning(
                file,
                format!("env.{k} is not \"{v}\" (catalog/steam.toml client.env)"),
            ));
        }
    }
}
