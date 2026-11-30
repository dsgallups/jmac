//! `cargo xtask expectations [--check]`: generates `tests/wine/expectations.toml` from
//! `spikes/graphics/results/v2/summary.tsv`, the selection table and `tests/wine/risk.toml`
//! (MILESTONES WP-0.4 task 10, WP-1.7 tasks 3 and 5).
//!
//! Owner: WP-0.4 (Quality) in M0; WP-1.7 (Quality) from M1.
//!
//! - The spike rows and the `new` plan cases come from `wtm_testkit::expectations::generate`
//!   over `catalog/*.toml` (or the testkit fixture catalog before WP-0.5's catalog existed).
//! - `risk.toml`'s `[[graphics]]` cases (D3D8 shader paths, the D3D9 readback app, CCR-0R.2-2) are
//!   appended as `new` cases. Each must be a step of its API's chain on the runtime (its chain
//!   step is filled in from the planner's walk), so a selection-table change that drops a renderer
//!   fails here instead of silently orphaning the case.
//! - `risk.toml`'s `[[verdict]]` tables set the measured `expect` of generated rows (spike or
//!   `new`), with the evidence appended to the row's `note`: an unexpected PASS fails the T3 gate
//!   until a verdict records it (§19).
//!
//! `--check` regenerates in memory and fails (exit 1) if the committed file differs. Prints
//! `expectations: <path> spike_rows=N fullscreen=N planned=N not_planned=N new=N`.

use crate::util;
use anyhow::{Context, Result, bail};
use std::process::ExitCode;
use wtm_testkit::expectations::{
    self, Case, Expect, ExpectationsFile, OUTPUT, PlanCase, SUMMARY, Status,
};
use wtm_testkit::fixtures;

/// The hand-maintained risk cases and verdicts, relative to the repo root.
pub const RISK: &str = "tests/wine/risk.toml";

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Fail if the committed file differs from what would be generated
    #[arg(long)]
    pub check: bool,
    /// Further arguments (none are defined)
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "ARGS"
    )]
    pub args: Vec<String>,
}

/// The generated file and the planner's chain steps on its runtime.
fn generate(tsv: &str) -> Result<(ExpectationsFile, Vec<PlanCase>)> {
    let catalog_dir = util::repo_root().join("catalog");
    let (catalog, label) = if catalog_dir.join("selection.toml").is_file() {
        (
            fixtures::catalog_from_dir(&catalog_dir, fixtures::FIXTURE_REV)
                .context("parse catalog/*.toml")?,
            "catalog/selection.toml",
        )
    } else {
        (
            fixtures::fixture_catalog(),
            "wtm-testkit fixture catalog; catalog/ is not there yet",
        )
    };
    let file = expectations::generate(tsv, &catalog, label)?;
    let rt = catalog
        .runtime_specs()
        .into_iter()
        .find(|r| r.artifact.id.as_str() == file.runtime)
        .with_context(|| format!("runtime {} is not in the catalog", file.runtime))?;
    let plan = expectations::plan_cases(&catalog, &rt)?;
    Ok((file, plan))
}

pub fn run(args: Args) -> Result<ExitCode> {
    if !args.args.is_empty() {
        bail!("unexpected arguments: {:?}", args.args);
    }
    let root = util::repo_root();
    let tsv =
        std::fs::read_to_string(root.join(SUMMARY)).with_context(|| format!("read {SUMMARY}"))?;
    let risk = std::fs::read_to_string(root.join(RISK)).with_context(|| format!("read {RISK}"))?;
    let (mut file, plan) = generate(&tsv)?;
    merge_risk(&mut file, &risk, &plan)?;
    let text = render(&file)?;
    let out = root.join(OUTPUT);
    let s = &file.summary;
    let line = format!(
        "expectations: {OUTPUT} spike_rows={} fullscreen={} planned={} not_planned={} new={}",
        s.spike_rows, s.fullscreen, s.planned, s.not_planned, s.new
    );
    if args.check {
        let current = std::fs::read_to_string(&out).unwrap_or_default();
        if current != text {
            eprintln!(
                "expectations: {OUTPUT} is out of date; run `cargo xtask expectations` and commit it"
            );
            return Ok(ExitCode::FAILURE);
        }
        println!("{line} (up to date)");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("mkdir {}", dir.display()))?;
    }
    std::fs::write(&out, text).with_context(|| format!("write {OUTPUT}"))?;
    println!("{line}");
    Ok(ExitCode::SUCCESS)
}

/// Appends `[[graphics]]` cases and applies `[[verdict]]` tables (see the module docs). `plan` is
/// every chain step the planner produces on the file's runtime.
pub fn merge_risk(file: &mut ExpectationsFile, risk: &str, plan: &[PlanCase]) -> Result<()> {
    let t: toml::Table = risk.parse().with_context(|| format!("parse {RISK}"))?;
    let rt_id = t
        .get("runtime")
        .and_then(toml::Value::as_str)
        .with_context(|| format!("{RISK}: no `runtime`"))?;
    if rt_id != file.runtime {
        bail!(
            "{RISK}: runtime {rt_id} is not the expectations' {}",
            file.runtime
        );
    }
    for g in t
        .get("graphics")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
    {
        let mut case: Case = g
            .clone()
            .try_into()
            .with_context(|| format!("{RISK}: a [[graphics]] case: {g}"))?;
        if file.cases.iter().any(|c| c.id == case.id) {
            bail!("{RISK}: case {} is already in the matrix", case.id);
        }
        if case.status != Status::New {
            bail!("{RISK}: case {}: risk cases have status `new`", case.id);
        }
        let step = plan
            .iter()
            .find(|p| {
                p.api == case.api
                    && p.bitness == case.bitness
                    && p.renderer == case.renderer
                    && p.vulkan_driver == case.vulkan_driver
            })
            .with_context(|| {
                format!(
                    "{RISK}: case {}: {} {} on {} is not a step of the planner's chain on {rt_id}",
                    case.id,
                    case.api.as_str(),
                    case.bitness.as_str(),
                    case.renderer
                )
            })?;
        case.chain_step = Some(step.chain_step);
        file.cases.push(case);
    }
    for v in t
        .get("verdict")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
    {
        let field = |k: &str| {
            v.get(k)
                .and_then(toml::Value::as_str)
                .with_context(|| format!("{RISK}: a [[verdict]] needs `{k}`: {v}"))
        };
        let id = field("id")?;
        let expect = match field("expect")? {
            "pass" => Expect::Pass,
            "fail" => Expect::Fail,
            other => bail!("{RISK}: verdict {id}: expect {other:?} (pass or fail)"),
        };
        let evidence = field("evidence")?;
        let case = file
            .cases
            .iter_mut()
            .find(|c| c.id == id)
            .with_context(|| format!("{RISK}: verdict for unknown case {id}"))?;
        case.expect = expect;
        let measured = format!("measured {}: {evidence}", expect_key(expect));
        case.note = Some(match case.note.take() {
            Some(n) => format!("{n}; {measured}"),
            None => measured,
        });
    }
    let count = |s: Status| {
        u32::try_from(file.cases.iter().filter(|c| c.status == s).count()).unwrap_or(u32::MAX)
    };
    file.summary.planned = count(Status::Planned);
    file.summary.not_planned = count(Status::NotPlanned);
    file.summary.new = count(Status::New);
    Ok(())
}

fn expect_key(e: Expect) -> &'static str {
    match e {
        Expect::Pass => "pass",
        Expect::Fail => "fail",
        Expect::Unknown => "unknown",
    }
}

/// The file text: a header comment naming every input, then the TOML.
pub fn render(file: &ExpectationsFile) -> Result<String> {
    let body = toml::to_string(file).context("serialise the expectations")?;
    Ok(format!(
        "# Generated by `cargo xtask expectations` from {}, the selection table ({}) and\n\
         # {RISK} (risk cases and measured verdicts).\n\
         # Do not edit by hand: change the inputs and regenerate; `cargo xtask expectations --check`\n\
         # fails when this file is out of date. Owner: Team Quality (WP-0.4 in M0, WP-1.7 from M1).\n\
         # status: planned (a spike row the planner produces; run) | not-planned (kept, not run) |\n\
         # new (planned, no spike row; run). expect: the measured verdict (`unknown` = never run).\n\
         # mode = fullscreen runs only under `cargo xtask it --fullscreen` (attended-lite).\n\n{body}",
        file.source, file.selection
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMMARY_TSV: &str = include_str!("../../spikes/graphics/results/v2/summary.tsv");

    #[test]
    fn expectations_merge_risk_cases_and_verdicts() {
        let (mut f, plan) = generate(SUMMARY_TSV).unwrap();
        let new_before = f.summary.new;
        let risk = r#"
schema = 1
runtime = "runtime/sikarugir-11.0_1"
[[graphics]]
id = "risk-sik-d3d8-vs-wined3d-vk"
status = "new"
api = "d3d8"
bitness = "x64"
renderer = "wined3d-vk"
vulkan_driver = "moltenvk-1.4.2"
app = "d3d8tri.exe"
args = ["--frames", "60", "--vs"]
mode = "windowed"
expect = "fail"
note = "vs.1.1"
[[verdict]]
id = "sik-d3d9-wined3dvk"
expect = "fail"
evidence = "readback = clear colour"
[[program]]
id = "ignored-by-xtask"
"#;
        merge_risk(&mut f, risk, &plan).unwrap();
        let c = f
            .cases
            .iter()
            .find(|c| c.id == "risk-sik-d3d8-vs-wined3d-vk")
            .unwrap();
        assert_eq!(c.chain_step, Some(2), "GL-first since CCR-0R.2-2");
        assert_eq!(f.summary.new, new_before + 1);
        let v = f
            .cases
            .iter()
            .find(|c| c.id == "sik-d3d9-wined3dvk")
            .unwrap();
        assert_eq!(v.expect, Expect::Fail);
        assert!(
            v.note
                .as_deref()
                .unwrap()
                .contains("measured fail: readback")
        );
        assert_eq!(
            v.spike.as_deref(),
            Some("PASS d3d9"),
            "the spike verdict stays"
        );
        let text = render(&f).unwrap();
        assert!(text.contains("tests/wine/risk.toml"));
        assert_eq!(ExpectationsFile::parse(&text).unwrap(), f);
    }

    #[test]
    fn expectations_refuse_risk_cases_outside_the_chain_and_bad_verdicts() {
        let (f, plan) = generate(SUMMARY_TSV).unwrap();
        let head = "schema = 1\nruntime = \"runtime/sikarugir-11.0_1\"\n";
        let off_chain = format!(
            "{head}[[graphics]]\nid = \"x\"\nstatus = \"new\"\napi = \"d3d11\"\nbitness = \"x64\"\n\
             renderer = \"wined3d-gl\"\napp = \"d3d11tri.exe\"\nargs = []\nmode = \"windowed\"\n\
             expect = \"fail\"\n"
        );
        assert!(merge_risk(&mut f.clone(), &off_chain, &plan).is_err());
        let unknown =
            format!("{head}[[verdict]]\nid = \"nope\"\nexpect = \"pass\"\nevidence = \"x\"\n");
        assert!(merge_risk(&mut f.clone(), &unknown, &plan).is_err());
        let bad =
            format!("{head}[[verdict]]\nid = \"sik-gl\"\nexpect = \"maybe\"\nevidence = \"x\"\n");
        assert!(merge_risk(&mut f.clone(), &bad, &plan).is_err());
        let dup = format!(
            "{head}[[graphics]]\nid = \"sik-gl\"\nstatus = \"new\"\napi = \"opengl\"\nbitness = \"x64\"\n\
             renderer = \"apple-gl\"\napp = \"gltri.exe\"\nargs = []\nmode = \"windowed\"\n\
             expect = \"fail\"\n"
        );
        assert!(merge_risk(&mut f.clone(), &dup, &plan).is_err());
        let other_rt = "schema = 1\nruntime = \"runtime/gcenx-wine-devel-11.21\"\n";
        assert!(merge_risk(&mut f.clone(), other_rt, &plan).is_err());
    }

    #[test]
    fn expectations_committed_risk_file_merges() {
        let (mut f, plan) = generate(SUMMARY_TSV).unwrap();
        let risk = std::fs::read_to_string(util::repo_root().join(RISK)).unwrap();
        merge_risk(&mut f, &risk, &plan).unwrap();
        assert!(f.cases.iter().any(|c| c.id.starts_with("risk-sik-d3d9rb")));
    }
}
