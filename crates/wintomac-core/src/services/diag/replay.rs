//! `wintomac replay <plan.json>` (ARCHITECTURE §19 "Replay"; kickoff WP-4.4 task 10): plans again
//! from the `inputs.json` beside the plan and compares.
//!
//! 1. `inputs.json` ([`wtm_model::RecordedInputs`], M4 contracts A12, written by WP-4.2's
//!    sessions) must sit beside `plan.json`; a session from before M4 has none (`not_found`).
//! 2. `inputs_hash=` is the hash of the recorded inputs as read. When it is not the plan's
//!    `provenance.inputs_hash`, the two files are not a pair (or one was edited), and
//!    `provenance.inputs_hash` is a difference.
//! 3. Rebase ([`wtm_diag::replay`]): when the inputs name another data root than this core's
//!    (a plan from another Mac or another root), its paths are rewritten onto this root in the
//!    inputs and in the recorded plan, so the plan made again is the launch on this root (§19:
//!    "reproduces a launch on another Mac"). Planning is pure, so the comparison itself does not
//!    depend on the rebase; [`replayed`] returns the re-made plan and the root it was rebased
//!    from, and the logs name it. The re-made plan's `provenance.inputs_hash` then necessarily
//!    differs (it hashes the rebased inputs), so it is not compared again; step 2 covers the pair.
//! 4. `wtm_plan::plan` on the inputs; the re-made plan is put in the recorded shape (a session's
//!    `plan.json` is the supervisor's copy, with its prefix ops applied and removed,
//!    [`wtm_diag::replay::as_recorded`]); every differing field of the two plans is a `diff[i]`.
//!    A planning error is one difference, `(no plan: <error>)`.

use crate::api::ReplayReport;
use crate::services::Services;
use serde_json::Value;
use std::path::{Path, PathBuf};
use wtm_model::{CoreError, Digest, LaunchPlan, PlanInputs, RecordedInputs};

pub(crate) async fn replay(s: &Services, plan: String) -> Result<ReplayReport, CoreError> {
    let data = s.root.data.clone();
    tokio::task::spawn_blocking(move || replay_at(Path::new(&plan), &data))
        .await
        .map_err(|e| CoreError::internal(format!("replay task: {e}")))?
}

fn read(p: &Path, what: &str) -> Result<String, CoreError> {
    std::fs::read_to_string(p).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CoreError::not_found(format!("{what} {} does not exist", p.display()))
        } else {
            CoreError::internal(format!("read {}: {e}", p.display()))
        }
    })
}

/// What a replay found.
#[derive(Debug)]
pub(crate) struct Replayed {
    /// The hash of the recorded inputs, as read.
    pub(crate) hash: Digest,
    pub(crate) diffs: Vec<String>,
    /// The plan made again, on this root (`None`: planning failed): the launch half of §19's
    /// replay; the report compares it, and only tests read it whole so far.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) plan: Option<LaunchPlan>,
    /// The recorded data root the inputs were rebased from, when it was not this one.
    pub(crate) rebased_from: Option<String>,
}

/// [`replay`] of `plan` against the data root `data`.
pub(crate) fn replay_at(plan: &Path, data: &Path) -> Result<ReplayReport, CoreError> {
    let r = replayed(plan, data)?;
    if let Some(from) = &r.rebased_from {
        tracing::info!(from = %from, to = %data.display(), "replay: rebased the recorded data root");
    }
    Ok(ReplayReport {
        plan: plan.display().to_string(),
        inputs_hash: r.hash.to_hex(),
        matches: r.diffs.is_empty(),
        diffs: r.diffs,
    })
}

/// The steps of the module docs.
pub(crate) fn replayed(plan: &Path, data: &Path) -> Result<Replayed, CoreError> {
    let plan_text = read(plan, "the plan")?;
    let inputs_path: PathBuf = plan
        .parent()
        .unwrap_or(Path::new("."))
        .join(RecordedInputs::FILE);
    let inputs_text = read(&inputs_path, "the recorded inputs").map_err(|e| {
        if e.kind == wtm_model::ErrorKind::NotFound {
            CoreError::not_found(format!(
                "{} has no {} beside it: sessions record their plan's inputs from M4 on",
                plan.display(),
                RecordedInputs::FILE
            ))
        } else {
            e
        }
    })?;
    let mut recorded: Value = serde_json::from_str(&plan_text)
        .map_err(|e| CoreError::invalid_input(format!("{}: {e}", plan.display())))?;
    let rec: RecordedInputs = serde_json::from_str(&inputs_text)
        .map_err(|e| CoreError::invalid_input(format!("{}: {e}", inputs_path.display())))?;
    if rec.schema > RecordedInputs::SCHEMA {
        return Err(CoreError::unsupported(format!(
            "{} has schema {}; this build reads up to {}",
            inputs_path.display(),
            rec.schema,
            RecordedInputs::SCHEMA
        )));
    }
    let hash = wtm_plan::inputs_hash(&rec.inputs);
    let hash_value =
        serde_json::to_value(hash).map_err(|e| CoreError::internal(format!("inputs hash: {e}")))?;
    let mut diffs = Vec::new();
    if recorded.pointer("/provenance/inputs_hash") != Some(&hash_value) {
        diffs.push("provenance.inputs_hash".to_owned());
    }
    let mut inputs_value = serde_json::to_value(&rec.inputs)
        .map_err(|e| CoreError::internal(format!("inputs: {e}")))?;
    let here = data.display().to_string();
    let rebased_from = match wtm_diag::replay::recorded_root(&inputs_value) {
        Some(from) if from != here => {
            wtm_diag::replay::rebase(&mut inputs_value, &from, &here);
            wtm_diag::replay::rebase(&mut recorded, &from, &here);
            Some(from)
        }
        _ => None,
    };
    let inputs: PlanInputs = serde_json::from_value(inputs_value)
        .map_err(|e| CoreError::internal(format!("rebased inputs: {e}")))?;
    let made = match wtm_plan::plan(&inputs) {
        Ok(p) => {
            let mut replayed =
                serde_json::to_value(&p).map_err(|e| CoreError::internal(format!("plan: {e}")))?;
            wtm_diag::replay::as_recorded(&mut replayed, &recorded);
            for f in wtm_diag::replay::diff(&recorded, &replayed) {
                if !(rebased_from.is_some() && f == "provenance.inputs_hash") && !diffs.contains(&f)
                {
                    diffs.push(f);
                }
            }
            Some(p)
        }
        Err(e) => {
            diffs.push(format!("(no plan: {})", e.to_string().replace('\n', " ")));
            None
        }
    };
    Ok(Replayed {
        hash,
        diffs,
        plan: made,
        rebased_from,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Xonotic's recorded inputs: its real scan (D3D9, OpenGL, Vulkan) and the catalog's real
    /// renderers, so its plan (wined3d-GL drawing through WineMetalGL) has prefix ops to link.
    const INPUTS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../wtm-diag/tests/fixtures/replay/recorded-inputs.json"
    ));
    /// The data root the fixture's inputs were recorded on.
    const RECORDED: &str = "/Users/test/Library/Application Support/wintomac-dev/home";

    /// A session dir with the fixture's inputs and the plan made from them, written as the
    /// session writes it: the supervisor's copy, its prefix ops applied and removed
    /// (`services/sessions.rs`).
    fn session(dir: &Path) -> (PathBuf, Value) {
        let rec: RecordedInputs = serde_json::from_str(INPUTS).unwrap();
        let plan = wtm_plan::plan(&rec.inputs).unwrap();
        assert!(
            !plan.prefix_ops.is_empty(),
            "the fixture's plan has prefix ops to clear"
        );
        let plan = LaunchPlan {
            prefix_ops: Vec::new(),
            ..plan
        };
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("inputs.json"), INPUTS).unwrap();
        let v = serde_json::to_value(&plan).unwrap();
        std::fs::write(
            dir.join("plan.json"),
            serde_json::to_string_pretty(&v).unwrap(),
        )
        .unwrap();
        (dir.join("plan.json"), v)
    }

    #[test]
    fn replay_of_an_untouched_session_matches() {
        let t = tempfile::tempdir().unwrap();
        let (p, _) = session(&t.path().join("s"));
        let r = replay_at(&p, Path::new(RECORDED)).unwrap();
        assert!(r.matches, "{:?}", r.diffs);
        assert!(r.diffs.is_empty());
        let rec: RecordedInputs = serde_json::from_str(INPUTS).unwrap();
        assert_eq!(r.inputs_hash, wtm_plan::inputs_hash(&rec.inputs).to_hex());
    }

    #[test]
    fn replay_compares_the_prefix_ops_a_plan_kept() {
        let t = tempfile::tempdir().unwrap();
        let (p, mut v) = session(&t.path().join("s"));
        // A plan that kept its ops (not the supervisor's copy) is compared with them.
        let rec: RecordedInputs = serde_json::from_str(INPUTS).unwrap();
        let full = serde_json::to_value(wtm_plan::plan(&rec.inputs).unwrap()).unwrap();
        v["prefix_ops"] = full["prefix_ops"].clone();
        std::fs::write(&p, v.to_string()).unwrap();
        assert!(replay_at(&p, Path::new(RECORDED)).unwrap().matches);
        v["prefix_ops"].as_array_mut().unwrap().pop();
        std::fs::write(&p, v.to_string()).unwrap();
        let r = replay_at(&p, Path::new(RECORDED)).unwrap();
        assert!(!r.matches);
        assert!(
            r.diffs.iter().all(|d| d.starts_with("prefix_ops[")),
            "{:?}",
            r.diffs
        );
    }

    #[test]
    fn replay_on_another_root_rebases_and_still_matches() {
        let t = tempfile::tempdir().unwrap();
        let (p, _) = session(&t.path().join("s"));
        let bob = "/Users/bob/Library/Application Support/jmac";
        let r = replayed(&p, Path::new(bob)).unwrap();
        assert!(r.diffs.is_empty(), "{:?}", r.diffs);
        assert_eq!(r.rebased_from.as_deref(), Some(RECORDED));
        // The plan made again is the launch on this root: its paths are under it, none under
        // the recorded one.
        let made = serde_json::to_string(&r.plan.unwrap()).unwrap();
        assert!(made.contains(bob), "{made}");
        assert!(!made.contains(RECORDED), "{made}");
        // On the recorded root itself nothing is rebased.
        let same = replayed(&p, Path::new(RECORDED)).unwrap();
        assert_eq!(same.rebased_from, None);
        assert!(
            serde_json::to_string(&same.plan.unwrap())
                .unwrap()
                .contains(RECORDED)
        );
    }

    #[test]
    fn replay_lists_each_changed_field_and_an_edited_pair() {
        let t = tempfile::tempdir().unwrap();
        let (p, mut v) = session(&t.path().join("s"));
        v["chosen"] = Value::from(7);
        v["prefix"] = Value::from("g-other-67e29fb3");
        std::fs::write(&p, serde_json::to_string(&v).unwrap()).unwrap();
        let r = replay_at(&p, Path::new(RECORDED)).unwrap();
        assert!(!r.matches);
        assert_eq!(r.diffs, ["chosen", "prefix"], "{:?}", r.diffs);
        // Inputs that are not the plan's: the pair is broken, and their own plan differs too.
        let mut rec: Value = serde_json::from_str(INPUTS).unwrap();
        rec["inputs"]["game"]["title"] = Value::from("Not Xonotic");
        std::fs::write(t.path().join("s/inputs.json"), rec.to_string()).unwrap();
        let r = replay_at(&p, Path::new(RECORDED)).unwrap();
        assert!(!r.matches);
        assert_eq!(r.diffs[0], "provenance.inputs_hash", "{:?}", r.diffs);
    }

    #[test]
    fn replay_needs_both_files() {
        let t = tempfile::tempdir().unwrap();
        let e = replay_at(&t.path().join("plan.json"), t.path()).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
        std::fs::write(t.path().join("plan.json"), "{}").unwrap();
        let e = replay_at(&t.path().join("plan.json"), t.path()).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
        assert!(e.message.contains("inputs.json"), "{}", e.message);
        std::fs::write(
            t.path().join("inputs.json"),
            "{\"schema\":9,\"inputs\":null}",
        )
        .unwrap();
        let e = replay_at(&t.path().join("plan.json"), t.path()).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput, "{e:?}");
    }
}
