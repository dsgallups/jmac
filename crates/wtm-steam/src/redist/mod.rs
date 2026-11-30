//! The dependencies stage of an install (ARCHITECTURE §12.2 step 6): the redistributables a depot
//! ships, run silently in the game's target prefix the way the Windows client would at first
//! launch (we launch directly, so the client never does).
//!
//! 1. **Find** ([`candidates`]): installers under `_CommonRedist/` in the install folder's file
//!    list, and the processes `installscript.vdf` runs ([`parse_installscript`]). Each is mapped
//!    through `catalog/redists.toml` (Compat's, WP-3.4) by the scan's first-match rule: a
//!    `common_redist` glob relative to `_CommonRedist/` (`*` never crosses a `/`), else an
//!    `installscript` file name. Unmatched installers stay unknown.
//! 2. **Plan** ([`plan`]): an allowlisted entry becomes a [`RedistStep`] with the depot's own
//!    installer on the prefix's drive (`D:\…` in a game prefix, `S:\steamapps\common\<dir>\…` in
//!    the Steam prefix); an `.msi` runs as `msiexec /i <file> <args>`. An entry that is not
//!    allowlisted is kept with its checks ([`Blocked`]); an unknown installer is [`Blocked`]
//!    without any.
//! 3. **Run** ([`run`]) over a [`RedistHost`] (the product's is [`PrefixRedistHost`]): a step
//!    already in `AppliedState.redists` is not looked at again; while any step is not, one
//!    snapshot of the prefix is taken before the stage's first Wine call (a served prefix cannot
//!    be snapshotted); a step whose every `done_if` check passes is skipped and recorded;
//!    otherwise the installer runs under its deadline. The loader's exit status
//!    is not the Windows exit code on Sikarugir (CCR-0R.2-3), so a step's result is its checks
//!    read again afterwards; a step that ran is recorded either way (a check that fails on a
//!    prefix that has the runtime costs one run only, WP-3.4), also when the checks cannot answer
//!    or the stage stops right after it ([`run_into`] keeps what it did for the caller to record),
//!    a step that timed out or could not start is not (it runs again next time). Blocked entries
//!    whose checks fail, and every unknown installer, become `needs-redist:<name>` flags ("Needs:
//!    <name>" on the game page, CCR-3.5-4).
//!
//! Nothing here downloads a redistributable: only what the depot ships runs (allowlisted
//! winetricks verbs for the rest are M4's, WP-4.3).

use crate::vdf;
use async_trait::async_trait;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use wtm_model::catalog::RedistEntry;
use wtm_model::{
    CoreError, DosPath, InstalledPrefix, IssueFlag, JobCx, PrefixHandle, PrefixProcesses,
    RedistStep, RegCheck, RegCmd, RegData, RegExpect, ToolOutput, WineTool,
};

/// The prefix of the issue flag an unmet redistributable gets (`needs-redist:openal-2.0.7`).
pub const NEEDS_PREFIX: &str = "needs-redist:";

/// `msiexec.exe` in every Wine prefix.
pub const MSIEXEC: &str = "C:\\windows\\system32\\msiexec.exe";

/// One `"Run Process"` entry of `installscript.vdf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptProcess {
    /// The entry's name (`DirectX`, `VCRedist`).
    pub name: String,
    /// `process N` values relative to the install folder (`_CommonRedist/DirectX/Jun2010/DXSETUP.exe`,
    /// `/`-separated), each with its `command N`, in `N` order. Processes outside the install
    /// folder (`%WinDir%\…`) are left out.
    pub processes: Vec<(String, Option<String>)>,
    /// `HasRunKey`: the registry key the client sets after running the entry.
    pub has_run_key: Option<String>,
}

/// Reads the `Run Process` entries of an `installscript.vdf` (text KeyValues; `[$WIN64]`-style
/// conditionals are not evaluated, so both variants of an entry are kept).
pub fn parse_installscript(text: &str) -> Result<Vec<ScriptProcess>, CoreError> {
    let root = vdf::parse_text(text).map_err(|e| {
        CoreError::integrity("an installscript.vdf is not readable").with_detail(e.to_string())
    })?;
    let script = root.obj("InstallScript").unwrap_or(&root);
    let mut out = Vec::new();
    for (key, v) in script.entries() {
        if !key.eq_ignore_ascii_case("Run Process") {
            continue;
        }
        let Some(run) = v.as_obj() else { continue };
        for (name, entry) in run.entries() {
            let Some(e) = entry.as_obj() else { continue };
            let mut numbered: Vec<(u32, String, Option<String>)> = Vec::new();
            for (k, val) in e.entries() {
                let lower = k.trim().to_ascii_lowercase();
                let Some(n) = lower.strip_prefix("process") else {
                    continue;
                };
                let n: u32 = n.trim().parse().unwrap_or(0);
                let Some(path) = val.as_str().and_then(|p| install_relative(&p)) else {
                    continue;
                };
                let command = e
                    .str(&format!("command {n}"))
                    .map(|c| c.trim().to_owned())
                    .filter(|c| !c.is_empty());
                numbered.push((n, path, command));
            }
            numbered.sort_by_key(|(n, _, _)| *n);
            out.push(ScriptProcess {
                name: name.to_owned(),
                processes: numbered.into_iter().map(|(_, p, c)| (p, c)).collect(),
                has_run_key: e
                    .str("HasRunKey")
                    .map(|k| k.trim().to_owned())
                    .filter(|k| !k.is_empty()),
            });
        }
    }
    Ok(out)
}

/// `%INSTALLDIR%\x\y.exe` → `x/y.exe`; anything outside the install folder → `None`.
fn install_relative(p: &str) -> Option<String> {
    let p = p.trim().replace('\\', "/");
    let lower = p.to_ascii_lowercase();
    let rest = if lower.starts_with("%installdir%") {
        &p["%installdir%".len()..]
    } else if p.starts_with('%') || p.chars().nth(1) == Some(':') || p.starts_with('/') {
        return None;
    } else {
        p.as_str()
    };
    let rest = rest.trim_start_matches('/');
    let ok = !rest.is_empty() && rest.split('/').all(|c| !c.is_empty() && c != "..");
    ok.then(|| rest.to_owned())
}

/// `wtm-pe`'s and `wtm-compat`'s glob rule: `*` matches any run of characters except `/`;
/// everything else matches itself; both sides lowercased.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p = pattern.to_ascii_lowercase().into_bytes();
    let t = text.to_ascii_lowercase().into_bytes();
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            if t[st] == b'/' {
                return false;
            }
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

/// The part of a path after its `_CommonRedist/` component (any case), `/`-separated.
fn under_common_redist(path: &str) -> Option<&str> {
    let lower = path.to_ascii_lowercase();
    if lower.starts_with("_commonredist/") {
        return Some(&path["_commonredist/".len()..]);
    }
    lower
        .find("/_commonredist/")
        .map(|i| &path[i + "/_commonredist/".len()..])
}

fn is_installer(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".exe") || l.ends_with(".msi")
}

fn file_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// One redistributable the depot ships.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The `catalog/redists.toml` id; `None` = not catalogued.
    pub id: Option<String>,
    /// The installer, relative to the install folder (`/`-separated, the depot's own case).
    pub rel: String,
}

/// The redistributables in `files` (paths relative to the install folder) and the `scripts`
/// (`installscript.vdf` texts), each mapped through `catalog` by the first matching entry, in
/// catalog order, then the unknown ones by path. One candidate per id (its first installer).
pub fn candidates(
    files: &[String],
    scripts: &[ScriptProcess],
    catalog: &[RedistEntry],
) -> Vec<Candidate> {
    let by_common = |rel: &str| {
        catalog.iter().position(|r| {
            r.common_redist
                .iter()
                .any(|p| glob_match(&p.replace('\\', "/"), rel))
        })
    };
    let by_script = |name: &str| {
        catalog
            .iter()
            .position(|r| r.installscript.iter().any(|n| n.eq_ignore_ascii_case(name)))
    };
    let mut known: Vec<(usize, String)> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    let mut add = |hit: Option<usize>, path: &str| match hit {
        Some(i) => {
            if !known.iter().any(|(k, _)| *k == i) {
                known.push((i, path.to_owned()));
            }
        }
        None => {
            if !unknown.iter().any(|u| u.eq_ignore_ascii_case(path)) {
                unknown.push(path.to_owned());
            }
        }
    };
    let mut files: Vec<&String> = files.iter().collect();
    files.sort();
    for f in files {
        let f = f.trim_start_matches('/');
        let Some(rel) = under_common_redist(f) else {
            continue;
        };
        if is_installer(rel) {
            add(by_common(rel), f);
        }
    }
    for s in scripts {
        for (p, _) in &s.processes {
            if !is_installer(p) {
                continue;
            }
            let hit = under_common_redist(p)
                .and_then(by_common)
                .or_else(|| by_script(file_name(p)));
            add(hit, p);
        }
    }
    known.sort_by_key(|(i, _)| *i);
    unknown.sort_by_key(|u| u.to_ascii_lowercase());
    known
        .into_iter()
        .map(|(i, rel)| Candidate {
            id: Some(catalog[i].id.clone()),
            rel,
        })
        .chain(unknown.into_iter().map(|rel| Candidate { id: None, rel }))
        .collect()
}

/// A redistributable that does not run by itself: not allowlisted (it is checked, and is
/// "Needs: <name>" only when a check fails) or unknown (always "Needs: <name>").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    pub id: Option<String>,
    /// The catalog's name, else the installer's path below `_CommonRedist/`.
    pub name: String,
    pub flag: IssueFlag,
    /// Empty for an unknown installer.
    pub done_if: Vec<RegCheck>,
}

/// What the dependencies stage will do in one prefix.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RedistPlan {
    pub steps: Vec<RedistStep>,
    pub blocked: Vec<Blocked>,
}

impl RedistPlan {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty() && self.blocked.is_empty()
    }

    /// The flags that hold without a look at the prefix: entries with no check to pass, so every
    /// unknown installer. A catalogued entry is "Needs" only once its check has failed.
    pub fn needs_unchecked(&self) -> impl Iterator<Item = &IssueFlag> {
        self.blocked
            .iter()
            .filter(|b| b.done_if.is_empty())
            .map(|b| &b.flag)
    }
}

/// `needs-redist:<slug>`: the slug of an unknown installer is its folder below `_CommonRedist/`
/// (`OpenAL/2.0.7/oalinst.exe` → `openal-2.0.7`), or the installer's name without `.exe` when it
/// sits elsewhere (`vcredist_x86.exe` → `vcredist-x86`); a catalogued one uses its id. Lowercase
/// letters, digits, `.` and `-` only, so the whole flag fits `IssueFlag` (64 characters).
pub fn needs_flag(id: Option<&str>, rel: &str) -> Result<IssueFlag, CoreError> {
    let raw = match id {
        Some(id) => id.to_owned(),
        None => {
            let stem = |p: &str| {
                let f = file_name(p);
                f.rsplit_once('.').map_or(f, |(s, _)| s).to_owned()
            };
            match under_common_redist(rel).map(|b| b.rsplit_once('/')) {
                Some(Some((dir, _))) if !dir.is_empty() => dir.to_owned(),
                _ => stem(rel),
            }
        }
    };
    let mut slug = String::new();
    for c in raw.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let max = 64 - NEEDS_PREFIX.len();
    let mut slug: String = slug.trim_matches(['-', '.']).chars().take(max).collect();
    while slug.ends_with(['-', '.']) {
        slug.pop();
    }
    if slug.is_empty() {
        slug.push_str("unknown");
    }
    IssueFlag::new(format!("{NEEDS_PREFIX}{slug}"))
        .map_err(|e| CoreError::internal(format!("the flag of {rel}: {e}")))
}

/// `root` + `rel` as a DOS path (`D:\` + `_CommonRedist/x.exe` → `D:\_CommonRedist\x.exe`).
pub fn dos_join(root: &DosPath, rel: &str) -> Result<DosPath, CoreError> {
    let base = root.as_str().trim_end_matches('\\');
    DosPath::new(format!("{base}\\{}", rel.replace('/', "\\")))
        .map_err(|e| CoreError::integrity(format!("installer path: {e}")))
}

/// The steps and blocked entries of `found` for a prefix where the install folder is `root`
/// (`D:\` in a game prefix, `S:\steamapps\common\<installdir>` in the Steam prefix).
pub fn plan(
    found: &[Candidate],
    catalog: &[RedistEntry],
    root: &DosPath,
) -> Result<RedistPlan, CoreError> {
    let mut p = RedistPlan::default();
    for c in found {
        let entry =
            c.id.as_deref()
                .and_then(|id| catalog.iter().find(|e| e.id == id));
        match entry {
            Some(e) if e.allow => {
                let installer = dos_join(root, &c.rel)?;
                let msi = c.rel.to_ascii_lowercase().ends_with(".msi");
                let (exe, args) = if msi {
                    let mut a = vec!["/i".to_owned(), installer.as_str().to_owned()];
                    a.extend(e.args.iter().cloned());
                    (
                        DosPath::new(MSIEXEC).map_err(|e| CoreError::internal(e.to_string()))?,
                        a,
                    )
                } else {
                    (installer, e.args.clone())
                };
                p.steps.push(RedistStep {
                    id: e.id.clone(),
                    exe,
                    args,
                    done_if: e.done_if.clone(),
                    deadline: e.deadline,
                });
            }
            Some(e) => p.blocked.push(Blocked {
                id: Some(e.id.clone()),
                name: e.name.clone(),
                flag: needs_flag(Some(&e.id), &c.rel)?,
                done_if: e.done_if.clone(),
            }),
            None => p.blocked.push(Blocked {
                id: None,
                name: under_common_redist(&c.rel).unwrap_or(&c.rel).to_owned(),
                flag: needs_flag(None, &c.rel)?,
                done_if: Vec::new(),
            }),
        }
    }
    Ok(p)
}

/// The prefix a plan runs in, as the runner needs it.
#[async_trait]
pub trait RedistHost: Send + Sync {
    /// Whether `check` passes in the prefix now (`reg query` semantics).
    async fn passes(&self, check: &RegCheck, cx: &JobCx) -> Result<bool, CoreError>;
    /// A snapshot of the prefix, taken once before the stage's first Wine call (§9.5).
    async fn snapshot(&self) -> Result<String, CoreError>;
    /// Runs one installer under its deadline.
    async fn run(&self, step: &RedistStep, cx: &JobCx) -> Result<ToolOutput, CoreError>;
}

/// What happened to one step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepOutcome {
    /// `AppliedState.redists` already had it.
    Applied,
    /// Every check already passed: skipped, recorded.
    Present,
    /// Ran, and its checks pass now.
    Installed,
    /// Ran, and a check still fails (recorded anyway: one run per prefix).
    RanChecksFail { code: i32 },
    /// Hit its deadline (not recorded; it runs again next time).
    TimedOut,
    /// Could not run (not recorded).
    Failed { reason: String },
}

impl StepOutcome {
    /// Whether `AppliedState.redists` records the step.
    pub fn recorded(&self) -> bool {
        matches!(
            self,
            StepOutcome::Applied
                | StepOutcome::Present
                | StepOutcome::Installed
                | StepOutcome::RanChecksFail { .. }
        )
    }

    pub fn key(&self) -> &'static str {
        match self {
            StepOutcome::Applied => "applied",
            StepOutcome::Present => "present",
            StepOutcome::Installed => "installed",
            StepOutcome::RanChecksFail { .. } => "ran-checks-fail",
            StepOutcome::TimedOut => "timed-out",
            StepOutcome::Failed { .. } => "failed",
        }
    }
}

/// What the dependencies stage did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RedistReport {
    pub steps: Vec<(String, StepOutcome)>,
    /// "Needs: <name>" flags: blocked entries whose checks fail, and unknown installers.
    pub needs: Vec<IssueFlag>,
    /// The ids `AppliedState.redists` holds afterwards (the earlier ones included).
    pub applied: BTreeSet<String>,
    /// The snapshot taken before the stage's first Wine call, if a step was not recorded yet.
    pub snapshot: Option<String>,
}

impl RedistReport {
    /// Steps that should run again (timed out or failed).
    pub fn failed(&self) -> impl Iterator<Item = &(String, StepOutcome)> {
        self.steps.iter().filter(|(_, o)| !o.recorded())
    }
}

async fn all_pass(
    checks: &[RegCheck],
    host: &dyn RedistHost,
    cx: &JobCx,
) -> Result<bool, CoreError> {
    if checks.is_empty() {
        return Ok(false);
    }
    for c in checks {
        if !host.passes(c, cx).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Runs `plan` in `host`'s prefix. `applied` is the prefix's `AppliedState.redists`.
pub async fn run(
    plan: &RedistPlan,
    applied: &BTreeSet<String>,
    host: &dyn RedistHost,
    cx: &JobCx,
) -> Result<RedistReport, CoreError> {
    let mut r = RedistReport::default();
    run_into(plan, applied, host, cx, &mut r).await?;
    Ok(r)
}

/// [`run`], filling `r` as it goes: when the stage stops early (cancelled between steps, a check
/// that cannot answer), `r.applied` still holds every step that ran, for the caller to record.
pub async fn run_into(
    plan: &RedistPlan,
    applied: &BTreeSet<String>,
    host: &dyn RedistHost,
    cx: &JobCx,
    r: &mut RedistReport,
) -> Result<(), CoreError> {
    r.applied.clone_from(applied);
    // The snapshot comes before the first Wine call of the stage: a check's `reg query` starts
    // the prefix's server, and a snapshot of a served prefix is refused (`Busy`, measured on
    // Sikarugir). So it is taken whenever a step is not recorded yet, even if its checks then
    // pass. A prefix already in use (the Steam client running) refuses it, and the stage
    // stops before anything changed; the caller keeps it pending for the next launch.
    if plan.steps.iter().any(|st| !applied.contains(&st.id)) {
        cx.check_cancelled()?;
        r.snapshot = Some(host.snapshot().await?);
    }
    for step in &plan.steps {
        cx.check_cancelled()?;
        if applied.contains(&step.id) {
            r.steps.push((step.id.clone(), StepOutcome::Applied));
            continue;
        }
        if all_pass(&step.done_if, host, cx).await? {
            r.applied.insert(step.id.clone());
            r.steps.push((step.id.clone(), StepOutcome::Present));
            continue;
        }
        cx.check_cancelled()?;
        let (outcome, stopped) = match host.run(step, cx).await {
            Ok(out) if out.timed_out => (StepOutcome::TimedOut, None),
            Ok(out) => match all_pass(&step.done_if, host, cx).await {
                Ok(true) => (StepOutcome::Installed, None),
                Ok(false) => (StepOutcome::RanChecksFail { code: out.code }, None),
                // It ran: that is recorded before anything else stops the stage.
                Err(e) if e.is_cancellation() => {
                    (StepOutcome::RanChecksFail { code: out.code }, Some(e))
                }
                Err(e) => {
                    tracing::warn!(redist = %step.id, error = %e, "its checks did not answer");
                    (StepOutcome::RanChecksFail { code: out.code }, None)
                }
            },
            Err(e) if e.is_cancellation() => return Err(e),
            Err(e) => (
                StepOutcome::Failed {
                    reason: e.to_string(),
                },
                None,
            ),
        };
        tracing::info!(
            redist = %step.id,
            exe = %step.exe,
            outcome = outcome.key(),
            "dependencies stage"
        );
        if outcome.recorded() {
            r.applied.insert(step.id.clone());
        }
        r.steps.push((step.id.clone(), outcome));
        if let Some(e) = stopped {
            return Err(e);
        }
    }
    for b in &plan.blocked {
        cx.check_cancelled()?;
        let met = match &b.id {
            Some(id) if applied.contains(id) => true,
            Some(_) => all_pass(&b.done_if, host, cx).await?,
            None => false,
        };
        if !met && !r.needs.contains(&b.flag) {
            tracing::info!(redist = %b.name, flag = %b.flag, "needs a redistributable jmac does not run");
            r.needs.push(b.flag.clone());
        }
    }
    Ok(())
}

/// One value of `reg query <key> [/v <name>]` output (`    <name>    <TYPE>    <data>`); the
/// default value is `(Default)` (asked for with an empty `name`). `None` when the line is
/// missing; `Some(None)` when it names a type this does not read.
pub fn reg_query_value(output: &str, name: &str) -> Option<Option<RegData>> {
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        let Some(rest) = line.strip_prefix("    ") else {
            continue;
        };
        let mut parts = rest.splitn(3, "    ");
        let (Some(n), Some(ty)) = (parts.next(), parts.next()) else {
            continue;
        };
        let data = parts.next().unwrap_or("").trim();
        let wanted = if name.is_empty() {
            n.eq_ignore_ascii_case("(Default)") || n.is_empty()
        } else {
            n.eq_ignore_ascii_case(name)
        };
        if !wanted {
            continue;
        }
        let num = |s: &str| -> Option<u64> {
            match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                Some(h) => u64::from_str_radix(h, 16).ok(),
                None => s.parse().ok(),
            }
        };
        return Some(match ty.trim().to_ascii_uppercase().as_str() {
            "REG_SZ" => Some(RegData::Sz(data.to_owned())),
            "REG_EXPAND_SZ" => Some(RegData::ExpandSz(data.to_owned())),
            "REG_MULTI_SZ" => Some(RegData::MultiSz(
                data.split("\\0")
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect(),
            )),
            "REG_DWORD" => num(data)
                .and_then(|n| u32::try_from(n).ok())
                .map(RegData::Dword),
            "REG_QWORD" => num(data).map(RegData::Qword),
            "REG_BINARY" => {
                let hex: String = data.chars().filter(|c| !c.is_whitespace()).collect();
                hex::decode(hex).ok().map(RegData::Binary)
            }
            _ => None,
        });
    }
    None
}

/// Whether the key itself is in `reg query <key>` output (its header line).
fn reg_query_has_key(output: &str, root_and_key: &str) -> bool {
    output
        .lines()
        .any(|l| l.trim_end_matches('\r').eq_ignore_ascii_case(root_and_key))
}

/// Whether `check` passes given `reg query` output for its key.
pub fn check_passes(check: &RegCheck, output: &str) -> bool {
    let full = format!("{}\\{}", check.hive.root(), check.key);
    if check.value.is_empty() && matches!(check.expect, RegExpect::Exists | RegExpect::Absent) {
        let has = reg_query_has_key(output, &full);
        return matches!(check.expect, RegExpect::Exists) == has;
    }
    let value = reg_query_value(output, &check.value);
    match (&check.expect, value) {
        (RegExpect::Exists, v) => v.is_some(),
        (RegExpect::Absent, v) => v.is_none(),
        (RegExpect::Equals(want), Some(Some(have))) => equal(want, &have),
        (RegExpect::Equals(_), _) => false,
        (RegExpect::NonZero, Some(Some(RegData::Dword(n)))) => n != 0,
        (RegExpect::NonZero, Some(Some(RegData::Qword(n)))) => n != 0,
        (RegExpect::NonZero, _) => false,
    }
}

/// Registry strings compare case-insensitively, as Windows does; numbers exactly.
fn equal(want: &RegData, have: &RegData) -> bool {
    match (want, have) {
        (RegData::Sz(a) | RegData::ExpandSz(a), RegData::Sz(b) | RegData::ExpandSz(b)) => {
            a.eq_ignore_ascii_case(b)
        }
        (RegData::Dword(a), RegData::Qword(b)) | (RegData::Qword(b), RegData::Dword(a)) => {
            u64::from(*a) == *b
        }
        _ => want == have,
    }
}

/// How long one `reg query` may take.
pub const REG_QUERY_DEADLINE: Duration = Duration::from_secs(30);

/// The product's [`RedistHost`]: a prefix attached to the supervisor (`PrefixProcesses`).
/// Checks are `reg query` through the running server (current even while the server lingers),
/// the snapshot is `wtm_prefix::snapshot::take`, installers run through `run_tool`.
pub struct PrefixRedistHost {
    procs: Arc<dyn PrefixProcesses>,
    prefix: InstalledPrefix,
    handle: PrefixHandle,
}

impl PrefixRedistHost {
    pub fn new(
        procs: Arc<dyn PrefixProcesses>,
        prefix: InstalledPrefix,
        handle: PrefixHandle,
    ) -> PrefixRedistHost {
        PrefixRedistHost {
            procs,
            prefix,
            handle,
        }
    }
}

fn read_log(out: &ToolOutput) -> String {
    std::fs::read(out.log.as_path())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

#[async_trait]
impl RedistHost for PrefixRedistHost {
    async fn passes(&self, check: &RegCheck, cx: &JobCx) -> Result<bool, CoreError> {
        cx.check_cancelled()?;
        let tool = WineTool::Reg(RegCmd::Query {
            hive: check.hive,
            key: check.key.clone(),
            value: (!check.value.is_empty()).then(|| check.value.clone()),
        });
        let out = self
            .procs
            .run_tool(&self.handle, tool, REG_QUERY_DEADLINE)
            .await?;
        if out.timed_out {
            return Err(CoreError::timeout(format!(
                "`reg query` of {} did not answer within {} s",
                check.key,
                REG_QUERY_DEADLINE.as_secs()
            )));
        }
        Ok(check_passes(check, &read_log(&out)))
    }

    async fn snapshot(&self) -> Result<String, CoreError> {
        let p = self.prefix.clone();
        tokio::task::spawn_blocking(move || {
            wtm_prefix::snapshot::take(&p, None, wtm_prefix::hive::now_secs())
        })
        .await
        .map_err(|e| CoreError::internal(format!("snapshot task: {e}")))?
        .map_err(CoreError::from)
    }

    async fn run(&self, step: &RedistStep, cx: &JobCx) -> Result<ToolOutput, CoreError> {
        cx.check_cancelled()?;
        let tool = WineTool::Exe {
            program: step.exe.clone(),
            args: step.args.clone(),
        };
        // Not abandoned on cancellation: an installer stopped half-way could leave the prefix
        // worse than either state, and the host bounds it by its deadline. The runner checks
        // for cancellation between steps.
        let deadline = Duration::from_millis(step.deadline.0);
        self.procs.run_tool(&self.handle, tool, deadline).await
    }
}

#[cfg(test)]
mod tests;
