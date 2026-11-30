//! `tests/wine/expectations.toml`: the canary matrix (ARCHITECTURE §19 T3), generated from the
//! spike summary `spikes/graphics/results/v2/summary.tsv` and the selection table (MILESTONES
//! WP-0.4 task 10; `cargo xtask expectations [--check]`).
//!
//! - Each **Sikarugir row** of the summary (34, 5 of them fullscreen) is mapped to the plan that
//!   would produce it: API and bitness from the test app, renderer and Vulkan driver from the row
//!   id. A row whose configuration is a step of the planner's chain for that API and bitness on
//!   Sikarugir is `planned`; any other row is `not-planned`, with the reason.
//! - The planner's chains are walked from the selection table (`catalog/selection.toml`, or the
//!   testkit fixture until WP-0.5's catalog exists): `api` steps are followed, D3DMetal
//!   (`requires_import`) is skipped, a chain ends at an engine switch (a test app cannot switch
//!   APIs), and each renderer must be stable-tier,
//!   support the bitness, satisfy Sikarugir's lane caps and have an install strategy there.
//! - A chain step with a test app and no spike row is a `new` case (expectation `unknown` until
//!   its first run).
//!
//! The expectation of a spike row is its verdict (`PASS` → `pass`, `FAIL` → `fail`, no verdict
//! → `unknown`); the T3 runner flags an unexpected PASS as well as an unexpected FAIL.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use wtm_model::catalog::{Catalog, ChainStep, SelectionFile};
use wtm_model::{Bitness, GfxApi, RendererId, RendererSpec, RuntimeSpec, Tier};

/// The file's schema.
pub const SCHEMA: u32 = 1;
/// The spike summary, relative to the repo root.
pub const SUMMARY: &str = "spikes/graphics/results/v2/summary.tsv";
/// The generated file, relative to the repo root.
pub const OUTPUT: &str = "tests/wine/expectations.toml";
/// The lane token of Sikarugir rows in the summary.
pub const SIKARUGIR_LANE: &str = "sik";

/// An expectations problem.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExpectationsError {
    #[error("summary line {line}: {why}")]
    Summary { line: usize, why: String },
    #[error("row {id}: {why}")]
    Row { id: String, why: String },
    #[error("catalog: {0}")]
    Catalog(String),
    #[error("toml: {0}")]
    Toml(String),
}

/// One row of the spike summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpikeRow {
    pub id: String,
    pub lane: String,
    pub cmd: String,
    pub verdict: String,
    pub mode: String,
}

/// Parses the summary TSV (header `id lane cmd verdict rc adapter resolution mode …`).
pub fn parse_summary(tsv: &str) -> Result<Vec<SpikeRow>, ExpectationsError> {
    let mut lines = tsv.lines().enumerate();
    let (_, header) = lines.next().ok_or(ExpectationsError::Summary {
        line: 1,
        why: "empty".into(),
    })?;
    let cols: Vec<&str> = header.split('\t').collect();
    let col = |name: &str| {
        cols.iter()
            .position(|c| *c == name)
            .ok_or_else(|| ExpectationsError::Summary {
                line: 1,
                why: format!("no `{name}` column"),
            })
    };
    let (ci, cl, cc, cv, cm) = (
        col("id")?,
        col("lane")?,
        col("cmd")?,
        col("verdict")?,
        col("mode")?,
    );
    let mut rows = Vec::new();
    for (i, line) in lines {
        if line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let get = |c: usize| f.get(c).map(|s| s.trim().to_owned()).unwrap_or_default();
        if f.len() <= ci.max(cl).max(cc).max(cv) {
            return Err(ExpectationsError::Summary {
                line: i + 1,
                why: "too few columns".into(),
            });
        }
        rows.push(SpikeRow {
            id: get(ci),
            lane: get(cl),
            cmd: get(cc),
            verdict: get(cv),
            mode: get(cm),
        });
    }
    Ok(rows)
}

/// A configuration the planner produces for one API and bitness: one chain step.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlanCase {
    pub api: GfxApi,
    pub bitness: Bitness,
    pub renderer: RendererId,
    pub vulkan_driver: Option<RendererId>,
    /// 1-based position in the chain after filtering.
    pub chain_step: u8,
}

/// The test app base name per API (`<base>.exe` is x64, `<base>32.exe` x86).
pub const TEST_APPS: [(GfxApi, &str); 6] = [
    (GfxApi::D3d12, "d3d12tri"),
    (GfxApi::D3d11, "d3d11tri"),
    (GfxApi::D3d9, "d3d9tri"),
    (GfxApi::D3d8, "d3d8tri"),
    (GfxApi::OpenGl, "gltri"),
    (GfxApi::Vulkan, "vktri"),
];

fn app_base(api: GfxApi) -> Option<&'static str> {
    TEST_APPS.iter().find(|(a, _)| *a == api).map(|(_, b)| *b)
}

/// `d3d11tri32.exe` → (D3D11, x86).
pub fn app_api(app: &str) -> Option<(GfxApi, Bitness)> {
    let stem = app.strip_suffix(".exe").unwrap_or(app);
    let (stem, bitness) = match stem.strip_suffix("32") {
        Some(s) => (s, Bitness::X86),
        None => (stem, Bitness::X64),
    };
    TEST_APPS
        .iter()
        .find(|(_, b)| *b == stem)
        .map(|(a, _)| (*a, bitness))
}

fn app_name(api: GfxApi, bitness: Bitness) -> Option<String> {
    let base = app_base(api)?;
    Some(match bitness {
        Bitness::X64 => format!("{base}.exe"),
        Bitness::X86 => format!("{base}32.exe"),
    })
}

fn expand(
    sel: &SelectionFile,
    api: GfxApi,
    bitness: Bitness,
    depth: u8,
    out: &mut Vec<(RendererId, Option<RendererId>)>,
) {
    let Some(row) = sel.row(api, bitness) else {
        return;
    };
    for step in &row.chain {
        match step {
            ChainStep::Renderer {
                requires_import: true,
                ..
            } => {}
            // What follows needs the game to switch APIs (`-dx11`); a single-API test app
            // cannot, so its chain ends here.
            ChainStep::EngineSwitch { .. } => break,
            ChainStep::Renderer {
                id, vulkan_driver, ..
            } => out.push((id.clone(), vulkan_driver.clone())),
            ChainStep::Api { api } if depth < 4 => expand(sel, *api, bitness, depth + 1, out),
            ChainStep::Api { .. } => {}
        }
    }
}

/// Why `renderer` is not viable for `bitness` on `rt`, if it is not.
fn rejection(spec: &RendererSpec, bitness: Bitness, rt: &RuntimeSpec) -> Option<String> {
    if spec.tier != Tier::Stable {
        return Some(format!("tier {:?}", spec.tier));
    }
    if !spec.bitness.contains(&bitness) {
        return Some(format!("no {} build", bitness.as_str()));
    }
    if !spec.needs.satisfied_by(&rt.lane, &rt.caps) {
        return Some("lane caps".into());
    }
    if spec.strategy_for(&rt.lane, &rt.caps).is_none() {
        return Some("no install strategy on this lane".into());
    }
    if spec.unix_arch.is_some_and(|a| a != rt.unix_arch) {
        return Some("unix arch".into());
    }
    if bitness == Bitness::X86
        && spec.id.as_str().starts_with("wined3d")
        && !rt.caps.wow64_wined3d_stable
    {
        return Some("32-bit wined3d is unstable on this lane (§10.3)".into());
    }
    None
}

/// Every chain step the planner produces on `rt` for an API with a test app.
pub fn plan_cases(catalog: &Catalog, rt: &RuntimeSpec) -> Result<Vec<PlanCase>, ExpectationsError> {
    let specs = catalog
        .renderer_specs()
        .map_err(|e| ExpectationsError::Catalog(e.to_string()))?;
    let mut out = Vec::new();
    for (api, _) in TEST_APPS {
        for bitness in [Bitness::X64, Bitness::X86] {
            let mut chain = Vec::new();
            expand(&catalog.selection, api, bitness, 0, &mut chain);
            let mut seen = BTreeSet::new();
            let mut step = 0u8;
            for (renderer, driver) in chain {
                let Some(spec) = specs.iter().find(|s| s.id == renderer) else {
                    continue;
                };
                if rejection(spec, bitness, rt).is_some() || !seen.insert(renderer.clone()) {
                    continue;
                }
                step += 1;
                out.push(PlanCase {
                    api,
                    bitness,
                    renderer,
                    vulkan_driver: driver,
                    chain_step: step,
                });
            }
        }
    }
    Ok(out)
}

/// How a case relates to the planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// A spike row whose configuration the planner produces: the T3 matrix runs it.
    Planned,
    /// A spike row whose configuration the planner never produces: kept for reference, not run.
    NotPlanned,
    /// A plan case with no spike row: run, expectation unknown until its first verdict.
    New,
}

/// The expected verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Expect {
    Pass,
    Fail,
    Unknown,
}

/// One case of the matrix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub id: String,
    pub status: Status,
    pub api: GfxApi,
    pub bitness: Bitness,
    pub renderer: RendererId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vulkan_driver: Option<RendererId>,
    /// The chain step (1-based) for planned and new cases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_step: Option<u8>,
    pub app: String,
    pub args: Vec<String>,
    /// `windowed` or `fullscreen` (fullscreen cases run only under `cargo xtask it --fullscreen`).
    pub mode: String,
    pub expect: Expect,
    /// The spike verdict, verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spike: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Counts for the header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub spike_rows: u32,
    pub fullscreen: u32,
    pub planned: u32,
    pub not_planned: u32,
    pub new: u32,
}

/// The whole file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectationsFile {
    pub schema: u32,
    pub runtime: String,
    pub source: String,
    pub selection: String,
    pub summary: Summary,
    #[serde(rename = "case")]
    pub cases: Vec<Case>,
}

impl ExpectationsFile {
    /// The cases the T3 runner runs (planned and new), windowed or fullscreen.
    pub fn runnable(&self, fullscreen: bool) -> impl Iterator<Item = &Case> {
        self.cases.iter().filter(move |c| {
            c.status != Status::NotPlanned && (c.mode == "fullscreen") == fullscreen
        })
    }

    pub fn parse(text: &str) -> Result<ExpectationsFile, ExpectationsError> {
        toml::from_str(text).map_err(|e| ExpectationsError::Toml(e.to_string()))
    }
}

/// The renderer and driver a summary row id names, and the variant tokens after it.
fn row_config(
    row: &SpikeRow,
    api: GfxApi,
) -> Result<(RendererId, Option<RendererId>, Vec<String>), ExpectationsError> {
    let err = |why: String| ExpectationsError::Row {
        id: row.id.clone(),
        why,
    };
    let rid = |s: &str| RendererId::new(s).map_err(|e| err(e.to_string()));
    let mvk = || rid("moltenvk-1.4.2").map(Some);
    let id = row.id.strip_prefix("fs-").unwrap_or(&row.id);
    if id == "sanity-sik-vk" {
        return Ok((rid("winevulkan")?, mvk()?, vec!["sanity".into()]));
    }
    let rest = id
        .strip_prefix("sik-")
        .ok_or_else(|| err("not a Sikarugir row id".into()))?;
    let mut tokens = rest.split('-');
    let _api_token = tokens.next();
    let toks: Vec<String> = tokens.map(str::to_owned).collect();
    let first = toks.first().map(String::as_str).unwrap_or("");
    let variants = |n: usize| toks.iter().skip(n).cloned().collect::<Vec<_>>();
    Ok(match (api, first) {
        (GfxApi::D3d9 | GfxApi::D3d11, "wined3d") => (rid("wined3d-gl")?, None, variants(1)),
        (GfxApi::D3d9 | GfxApi::D3d11, "wined3dvk") => (rid("wined3d-vk")?, mvk()?, variants(1)),
        (GfxApi::D3d10 | GfxApi::D3d11, "dxmt") => (rid("dxmt-0.80")?, None, variants(1)),
        (GfxApi::D3d10 | GfxApi::D3d11 | GfxApi::D3d9, "dxvkm") => {
            (rid("dxvk-macos-1.10.3")?, mvk()?, variants(1))
        }
        (GfxApi::D3d12, "vkd3d") => (rid("vkd3d-wine")?, mvk()?, variants(1)),
        (GfxApi::OpenGl, "wmgl") => (rid("winemetalgl-3.9.0")?, None, variants(1)),
        (GfxApi::OpenGl, _) => (rid("apple-gl")?, None, variants(0)),
        (GfxApi::Vulkan, "default") => (rid("winevulkan")?, None, variants(1)),
        (GfxApi::Vulkan, "mvk142") => (rid("winevulkan")?, mvk()?, variants(1)),
        _ => return Err(err(format!("unknown renderer token {first:?} for {api:?}"))),
    })
}

fn expect_of(verdict: &str) -> Expect {
    if verdict.starts_with("PASS") {
        Expect::Pass
    } else if verdict.starts_with("FAIL") {
        Expect::Fail
    } else {
        Expect::Unknown
    }
}

/// Generates the file from the summary text and a catalog. `selection` labels where the
/// selection table came from.
pub fn generate(
    tsv: &str,
    catalog: &Catalog,
    selection: &str,
) -> Result<ExpectationsFile, ExpectationsError> {
    let rt = catalog
        .runtime_specs()
        .into_iter()
        .find(|r| r.artifact.id.as_str().starts_with("runtime/sikarugir"))
        .ok_or_else(|| ExpectationsError::Catalog("no Sikarugir runtime".into()))?;
    let plan = plan_cases(catalog, &rt)?;
    let rows: Vec<SpikeRow> = parse_summary(tsv)?
        .into_iter()
        .filter(|r| r.lane == SIKARUGIR_LANE)
        .collect();
    let mut cases = Vec::new();
    let mut covered = BTreeSet::new();
    for row in &rows {
        let mut words = row.cmd.split_whitespace();
        let app = words.next().unwrap_or_default().to_owned();
        let args: Vec<String> = words.map(str::to_owned).collect();
        let (api, bitness) = app_api(&app).ok_or_else(|| ExpectationsError::Row {
            id: row.id.clone(),
            why: format!("unknown test app {app}"),
        })?;
        let (renderer, driver, variants) = row_config(row, api)?;
        let hit = plan.iter().find(|p| {
            p.api == api
                && p.bitness == bitness
                && p.renderer == renderer
                && p.vulkan_driver == driver
        });
        let sel_row = catalog.selection.row(api, bitness);
        let (status, chain_step, mut note) = if variants.iter().any(|v| v == "dbg") {
            (
                Status::NotPlanned,
                None,
                Some("a WINEDEBUG diagnostics rerun of sik-gl, not a separate plan".to_owned()),
            )
        } else if let Some(p) = hit {
            covered.insert((
                p.api,
                p.bitness,
                p.renderer.clone(),
                p.vulkan_driver.clone(),
            ));
            (Status::Planned, Some(p.chain_step), None)
        } else {
            let in_chain = plan
                .iter()
                .any(|p| p.api == api && p.bitness == bitness && p.renderer == renderer);
            let why = if in_chain && driver.is_none() {
                "the planner always pairs it with a Vulkan driver: Sikarugir's loader needs an ICD (vulkan.icd_required)".to_owned()
            } else if sel_row.is_some_and(|r| r.never.contains(&renderer)) {
                format!(
                    "{renderer} is in the Never list of the {} {} row (§10.2)",
                    api.as_str(),
                    bitness.as_str()
                )
            } else {
                format!(
                    "{renderer} is not in the {} {} chain on Sikarugir (§10.2)",
                    api.as_str(),
                    bitness.as_str()
                )
            };
            (Status::NotPlanned, None, Some(why))
        };
        if status == Status::Planned {
            let v: Vec<&str> = variants
                .iter()
                .map(String::as_str)
                .filter(|v| *v != "mvk142" && *v != "32")
                .collect();
            if v.contains(&"probe") {
                note = Some("the §10.6 canary probe shape".into());
            } else if !v.is_empty() {
                note = Some(format!("variant: {}", v.join(", ")));
            }
        }
        cases.push(Case {
            id: row.id.clone(),
            status,
            api,
            bitness,
            renderer,
            vulkan_driver: driver,
            chain_step,
            app,
            args,
            mode: if row.mode.is_empty() {
                "windowed".into()
            } else {
                row.mode.clone()
            },
            expect: expect_of(&row.verdict),
            spike: Some(row.verdict.clone()),
            note,
        });
    }
    for p in &plan {
        let key = (
            p.api,
            p.bitness,
            p.renderer.clone(),
            p.vulkan_driver.clone(),
        );
        if covered.contains(&key) {
            continue;
        }
        let Some(app) = app_name(p.api, p.bitness) else {
            continue;
        };
        let suffix = if p.bitness == Bitness::X86 { "-32" } else { "" };
        let note = if p.api == GfxApi::D3d8 {
            "no spike row; d3d8tri is in tools/m0r/testapps until WP-1.7 moves it (first verdicts: docs/design/m0r/media-d3d8.md)"
        } else {
            "no spike row: planned for Sikarugir, never measured"
        };
        cases.push(Case {
            id: format!("new-sik-{}-{}{suffix}", p.api.as_str(), p.renderer),
            status: Status::New,
            api: p.api,
            bitness: p.bitness,
            renderer: p.renderer.clone(),
            vulkan_driver: p.vulkan_driver.clone(),
            chain_step: Some(p.chain_step),
            app,
            args: vec!["--frames".into(), "60".into()],
            mode: "windowed".into(),
            expect: Expect::Unknown,
            spike: None,
            note: Some(note.into()),
        });
    }
    let count = |s: Status| {
        u32::try_from(cases.iter().filter(|c| c.status == s).count()).unwrap_or(u32::MAX)
    };
    let summary = Summary {
        spike_rows: u32::try_from(rows.len()).unwrap_or(u32::MAX),
        fullscreen: u32::try_from(rows.iter().filter(|r| r.mode == "fullscreen").count())
            .unwrap_or(u32::MAX),
        planned: count(Status::Planned),
        not_planned: count(Status::NotPlanned),
        new: count(Status::New),
    };
    Ok(ExpectationsFile {
        schema: SCHEMA,
        runtime: rt.artifact.id.to_string(),
        source: SUMMARY.into(),
        selection: selection.into(),
        summary,
        cases,
    })
}

/// The file text: a header comment, then the TOML.
pub fn render(file: &ExpectationsFile) -> Result<String, ExpectationsError> {
    let body = toml::to_string(file).map_err(|e| ExpectationsError::Toml(e.to_string()))?;
    Ok(format!(
        "# Generated by `cargo xtask expectations` from {} and the selection table ({}).\n\
         # Do not edit by hand: change the inputs and regenerate; `cargo xtask expectations --check`\n\
         # fails when this file is out of date. Owner: Team Quality (WP-0.4 in M0, WP-1.7 from M1).\n\
         # status: planned (a spike row the planner produces; run) | not-planned (kept, not run) |\n\
         # new (planned, no spike row; run, expectation unknown). mode = fullscreen runs only under\n\
         # `cargo xtask it --fullscreen` (attended-lite).\n\n{body}",
        file.source, file.selection
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::fixture_catalog;

    const SUMMARY_TSV: &str = include_str!("../../../spikes/graphics/results/v2/summary.tsv");

    #[test]
    fn expectations_map_every_sikarugir_row() {
        let f = generate(SUMMARY_TSV, &fixture_catalog(), "fixture").unwrap();
        assert_eq!(f.summary.spike_rows, 34);
        assert_eq!(f.summary.fullscreen, 5);
        let spike: Vec<&Case> = f.cases.iter().filter(|c| c.spike.is_some()).collect();
        assert_eq!(spike.len(), 34);
        assert_eq!(f.summary.planned + f.summary.not_planned, 34);
        let by_id = |id: &str| f.cases.iter().find(|c| c.id == id).unwrap();
        // The defaults of §10.2 on Sikarugir.
        let dxmt = by_id("sik-d3d11-dxmt");
        assert_eq!(
            (dxmt.status, dxmt.chain_step, dxmt.expect),
            (Status::Planned, Some(1), Expect::Pass)
        );
        assert_eq!(by_id("sik-d3d11-dxvkm").chain_step, Some(2));
        // D3D8/D3D9 are GL-first since CCR-0R.2-2.
        assert_eq!(by_id("sik-d3d9-wined3d").chain_step, Some(1));
        assert_eq!(by_id("sik-d3d9-wined3dvk").chain_step, Some(2));
        assert_eq!(by_id("sik-gl-wmgl").chain_step, Some(1));
        assert_eq!(by_id("sik-gl").status, Status::Planned);
        assert_eq!(by_id("sik-gl").expect, Expect::Fail);
        assert_eq!(by_id("sik-d3d12-vkd3d-mvk142").status, Status::Planned);
        assert_eq!(by_id("fs-sik-d3d11-dxmt").mode, "fullscreen");
        // Configurations the planner never produces.
        assert_eq!(by_id("sik-d3d11-wined3d").status, Status::NotPlanned);
        assert_eq!(by_id("sik-d3d11-wined3dvk").status, Status::NotPlanned);
        let vkd = by_id("sik-vk-default");
        assert_eq!(vkd.status, Status::NotPlanned);
        assert!(vkd.note.as_deref().unwrap().contains("ICD"));
        assert_eq!(by_id("sik-gl-dbg").status, Status::NotPlanned);
        assert!(
            by_id("sik-d3d11-dxmt-probe")
                .note
                .as_deref()
                .unwrap()
                .contains("probe")
        );
        // New plan cases: D3D12 x86, D3D8 (both renderers, both bitnesses), GL x86 on Apple GL.
        let new: BTreeSet<&str> = f
            .cases
            .iter()
            .filter(|c| c.status == Status::New)
            .map(|c| c.id.as_str())
            .collect();
        assert!(new.contains("new-sik-d3d12-vkd3d-wine-32"), "{new:?}");
        assert!(new.contains("new-sik-d3d8-wined3d-vk"), "{new:?}");
        assert!(new.contains("new-sik-opengl-apple-gl-32"), "{new:?}");
        assert_eq!(f.summary.new as usize, new.len());
        assert!(
            f.cases
                .iter()
                .filter(|c| c.status == Status::New)
                .all(|c| c.expect == Expect::Unknown)
        );
        // Runnable sets.
        assert_eq!(f.runnable(true).count(), 5);
        assert!(f.runnable(false).all(|c| c.mode == "windowed"));
    }

    #[test]
    fn expectations_render_round_trips() {
        let f = generate(SUMMARY_TSV, &fixture_catalog(), "fixture").unwrap();
        let text = render(&f).unwrap();
        assert!(text.starts_with("# Generated by `cargo xtask expectations`"));
        assert_eq!(ExpectationsFile::parse(&text).unwrap(), f);
        assert_eq!(
            render(&generate(SUMMARY_TSV, &fixture_catalog(), "fixture").unwrap()).unwrap(),
            text
        );
    }

    #[test]
    fn expectations_reject_unknown_rows() {
        let tsv = "id\tlane\tcmd\tverdict\trc\tadapter\tresolution\tmode\nsik-d3d11-bogus\tsik\td3d11tri.exe\tPASS\t0\t\t\twindowed\n";
        assert!(generate(tsv, &fixture_catalog(), "x").is_err());
        let tsv = "id\tlane\tcmd\tverdict\trc\tadapter\tresolution\tmode\nsik-x\tsik\tfoo.exe\tPASS\t0\t\t\twindowed\n";
        assert!(generate(tsv, &fixture_catalog(), "x").is_err());
        assert!(parse_summary("").is_err());
        assert!(parse_summary("a\tb\n").is_err());
        assert_eq!(app_api("vktri32.exe"), Some((GfxApi::Vulkan, Bitness::X86)));
        assert_eq!(app_api("hello64.exe"), None);
    }
}
