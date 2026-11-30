//! Where canary runs are kept (ARCHITECTURE §18: "stored per (macOS build, artifact_set_hash)").
//!
//! - `<data>/diag/canaries/<macos build>/<set16>/<unix ms>.json`: one report per run (every case,
//!   its verdict, reason, measured keys and leaks). `<set16>` is the first 16 hex digits of the
//!   run's `artifact_set`.
//! - `<data>/diag/canaries/last.toml`: the newest run's build, artifact set, runtime and counts;
//!   `doctor`'s `macos` check reads it to prompt a canary run after a macOS update or once the
//!   installed artifacts changed (a runtime or renderer update or install, §18).
//!
//! `artifact_set` is `wtm_plan::hash::artifact_set_hash` (hex) over every artifact installed
//! when the run started (`<id>@<version>#<sha256>` of each receipt); the core computes it, since
//! `wtm-diag` does not depend on `wtm-plan`. A report written before it existed reads back with
//! an empty set, which matches no installed set.

use crate::canary::CaseResult;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The summary of the newest run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastRun {
    pub macos_build: String,
    /// The run's artifact set (hex; empty in a report from before it was recorded).
    #[serde(default)]
    pub artifact_set: String,
    pub runtime: String,
    pub unix_ms: u64,
    pub total: u32,
    pub passed: u32,
    pub unexpected: u32,
    pub leaks: u32,
    /// The JSON report.
    pub report: String,
}

/// One case in a stored report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCase {
    pub id: String,
    pub renderer: Option<String>,
    pub verdict: String,
    pub expected: String,
    pub reason: String,
    pub elapsed_ms: u64,
    pub leaks: u32,
    /// The measured keys of the case (`fps`, `reader_create_ms`, …).
    pub measured: BTreeMap<String, String>,
}

/// A stored report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredReport {
    pub schema: u32,
    pub macos_build: String,
    /// See the module docs.
    #[serde(default)]
    pub artifact_set: String,
    pub runtime: String,
    pub unix_ms: u64,
    pub cases: Vec<StoredCase>,
}

fn dir(data: &Path) -> PathBuf {
    data.join("diag").join("canaries")
}

/// The newest run, if any.
pub fn last(data: &Path) -> Option<LastRun> {
    let text = std::fs::read_to_string(dir(data).join("last.toml")).ok()?;
    toml::from_str(&text).ok()
}

/// The stored reports of one macOS build and artifact set (`<build>/<set16>/*.json`), oldest
/// first; an unreadable report is skipped.
pub fn reports(data: &Path, macos_build: &str, artifact_set: &str) -> Vec<StoredReport> {
    let set16: String = artifact_set.chars().take(16).collect();
    let d = dir(data).join(sanitize(macos_build)).join(sanitize(&set16));
    let mut files: Vec<PathBuf> = std::fs::read_dir(&d)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    let mut out: Vec<StoredReport> = files
        .iter()
        .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
        .filter(|r: &StoredReport| r.artifact_set == artifact_set)
        .collect();
    out.sort_by_key(|r| r.unix_ms);
    out
}

/// The newest run of each case across `reports` (oldest first): `(case, runtime, unix_ms)`, by
/// case id.
pub fn last_per_case(reports: &[StoredReport]) -> Vec<(StoredCase, String, u64)> {
    let mut by: BTreeMap<String, (StoredCase, String, u64)> = BTreeMap::new();
    for r in reports {
        for c in &r.cases {
            let newer = by.get(&c.id).is_none_or(|(_, _, t)| r.unix_ms >= *t);
            if newer {
                by.insert(c.id.clone(), (c.clone(), r.runtime.clone(), r.unix_ms));
            }
        }
    }
    by.into_values().collect()
}

/// Turns case results into the stored shape (measured keys only).
pub fn stored_cases(
    results: &[CaseResult],
    measure: &dyn Fn(&str) -> Vec<String>,
) -> Vec<StoredCase> {
    results
        .iter()
        .map(|r| StoredCase {
            id: r.id.clone(),
            renderer: r.renderer.as_ref().map(|x| x.to_string()),
            verdict: if r.judgement.passed { "pass" } else { "fail" }.into(),
            expected: r.expect.key().into(),
            reason: r.judgement.reason.clone(),
            elapsed_ms: r.elapsed_ms,
            leaks: r.leaks,
            measured: measure(&r.id)
                .into_iter()
                .filter_map(|k| r.judgement.key(&k).map(|v| (k, v.to_owned())))
                .collect(),
        })
        .collect()
}

/// Writes the report and `last.toml` (atomically: temp file + rename).
pub fn record(data: &Path, report: &StoredReport) -> std::io::Result<PathBuf> {
    let set16: String = report.artifact_set.chars().take(16).collect();
    let build_dir = dir(data)
        .join(sanitize(&report.macos_build))
        .join(sanitize(&set16));
    std::fs::create_dir_all(&build_dir)?;
    let path = build_dir.join(format!("{}.json", report.unix_ms));
    let json = serde_json::to_string_pretty(report).map_err(std::io::Error::other)?;
    write_atomic(&path, json.as_bytes())?;
    let count = |f: &dyn Fn(&StoredCase) -> bool| {
        u32::try_from(report.cases.iter().filter(|c| f(c)).count()).unwrap_or(u32::MAX)
    };
    let last = LastRun {
        macos_build: report.macos_build.clone(),
        artifact_set: report.artifact_set.clone(),
        runtime: report.runtime.clone(),
        unix_ms: report.unix_ms,
        total: count(&|_| true),
        passed: count(&|c| c.verdict == "pass"),
        unexpected: count(&|c| {
            !(c.expected == "unknown" || (c.expected == "pass") == (c.verdict == "pass"))
        }),
        leaks: report.cases.iter().map(|c| c.leaks).sum(),
        report: path.display().to_string(),
    };
    let toml = toml::to_string(&last).map_err(std::io::Error::other)?;
    write_atomic(&dir(data).join("last.toml"), toml.as_bytes())?;
    Ok(path)
}

fn sanitize(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    if t.is_empty() { "unknown".into() } else { t }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canary_store_records_and_reads_back_the_last_run() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(last(tmp.path()).is_none());
        let report = StoredReport {
            schema: 1,
            macos_build: "25G83".into(),
            artifact_set: "ab12".repeat(16),
            runtime: "runtime/sikarugir-11.0_1".into(),
            unix_ms: 1_793_600_000_000,
            cases: vec![
                StoredCase {
                    id: "a".into(),
                    renderer: Some("wined3d-gl".into()),
                    verdict: "pass".into(),
                    expected: "pass".into(),
                    reason: "PASS d3d9".into(),
                    elapsed_ms: 3000,
                    leaks: 0,
                    measured: [("fps".to_owned(), "2100.5".to_owned())].into(),
                },
                StoredCase {
                    id: "b".into(),
                    renderer: None,
                    verdict: "pass".into(),
                    expected: "fail".into(),
                    reason: "PASS mf".into(),
                    elapsed_ms: 5000,
                    leaks: 1,
                    measured: BTreeMap::new(),
                },
            ],
        };
        let p = record(tmp.path(), &report).unwrap();
        assert!(p.ends_with("diag/canaries/25G83/ab12ab12ab12ab12/1793600000000.json"));
        let back: StoredReport =
            serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(back, report);
        let l = last(tmp.path()).unwrap();
        assert_eq!((l.total, l.passed, l.unexpected, l.leaks), (2, 2, 1, 1));
        assert_eq!(l.macos_build, "25G83");
        assert_eq!(l.artifact_set, "ab12".repeat(16));
        // A `last.toml` from before the artifact set was recorded still reads (empty set).
        let old = "macos_build = \"25G83\"\nruntime = \"runtime/sikarugir-11.0_1\"\nunix_ms = 1\n\
                   total = 0\npassed = 0\nunexpected = 0\nleaks = 0\nreport = \"r.json\"\n";
        std::fs::write(tmp.path().join("diag/canaries/last.toml"), old).unwrap();
        assert_eq!(last(tmp.path()).unwrap().artifact_set, "");
        // The matrix's rows: the newest run per case of this build and set.
        let mut later = report.clone();
        later.unix_ms += 1000;
        later.cases.truncate(1);
        later.cases[0].verdict = "fail".into();
        record(tmp.path(), &later).unwrap();
        let mut other_set = report.clone();
        other_set.artifact_set = "cd34".repeat(16);
        record(tmp.path(), &other_set).unwrap();
        let rows = last_per_case(&reports(tmp.path(), "25G83", &"ab12".repeat(16)));
        let v: Vec<(&str, &str, u64)> = rows
            .iter()
            .map(|(c, _, t)| (c.id.as_str(), c.verdict.as_str(), *t))
            .collect();
        assert_eq!(
            v,
            [
                ("a", "fail", 1_793_600_001_000),
                ("b", "pass", 1_793_600_000_000)
            ]
        );
        assert!(reports(tmp.path(), "25G84", &"ab12".repeat(16)).is_empty());
    }
}
