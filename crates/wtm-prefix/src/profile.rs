//! Template profile revisions and their deltas (ARCHITECTURE §9.1 step 3; M4 WP-4.7 task 10).
//!
//! A prefix keeps the profile of the template it was cloned from (`PrefixMeta.profile_rev`, the
//! revision **applied** to it, M4 contracts A14). A newer build brings it up to
//! [`TEMPLATE_REV`] at its next launch ([`upgrade`], called by the prefix service's
//! `ensure_for_launch`), so a prefix never needs a reset to get a profile fix:
//!
//! - [`ops_at`] is the whole profile of one revision, [`steps_added_by`] the Wine steps a revision
//!   adds (r3: `regsvr32 /s mscoree.dll`, wine-mono's support package), and [`delta`] the
//!   difference between two revisions: values the newer profile writes or changes, and values the
//!   older one wrote that the newer one no longer writes (deleted).
//! - [`upgrade`] applies a delta: registry values offline while no wineserver serves the prefix,
//!   else through the host's `reg_import` (`OnlineRegExe`, §9.3: the Steam prefix while its client
//!   runs); a value that one of the prefix's applied ops sets is left alone (the plan has the last
//!   word). So is a value the prefix holds that its old revision never wrote (the user's own,
//!   from winecfg or `reg`): a delta value is written only where the hive has none or still has
//!   the old revision's, and deleted only where it still has the old revision's. While a server
//!   runs, the hive files on disk are what is read (the server saves them every few seconds). The
//!   steps run through the host; a server the step itself started is ended again, so a launch
//!   starts its own as before. `profile_rev` is bumped and the meta written last.
//! - [`value_at`] is what reconcile puts back for a dropped op: the value of the prefix's own
//!   revision.
//!
//! **Revisions** (keep this list and `wtm_runtime::template::TEMPLATE_REV`'s in step):
//! - 1: AeDebug (`Auto=0`, no `Debugger`, both registry views), `winemenubuilder.exe` disabled,
//!   `Left/RightOptionIsAlt=y`, real user folders.
//! - 2: the rest of §11.4's `Global` native-feel defaults (`Left/RightCommandIsCtrl=n`,
//!   `RetinaMode=n`, `Control Panel\Desktop` `LogPixels=96`).
//! - 3: no registry change; the step [`ProfileStep::MonoSupport`].
//! - 4: AeDebug `Auto=1` (Wine's own default) in both registry views, still no `Debugger`, and
//!   `winedbg.exe` disabled in `HKCU\Software\Wine\DllOverrides` beside `winemenubuilder.exe`.
//!   With `Auto=0`, Wine's `start_debugger` (kernelbase) asks "Exception raised … Do you wish to
//!   debug it?" (a Yes/No `MessageBoxA`) in any crashing process that has `user32` loaded, before
//!   any debugger and whatever `WINEDLLOVERRIDES` says, and the process waits for the answer
//!   (contract-changes "M4: follow-up, Wine's crash prompt"). With `Auto=1` Wine goes straight to
//!   `winedbg --auto`, which `winedbg.exe=d` refuses, so the process exits with its exception.
//!   The registry override keeps that true for a Wine process started without wintomac's env.

use crate::error::PrefixError;
use crate::{hive, layout, server, template};
use std::path::Path;
use std::time::{Duration, Instant};
use wtm_model::{
    Hive, InstalledPrefix, InstalledRuntime, PrefixOp, PrefixProcesses, RegData, RegOp, StopMode,
    StopTarget, WineTool,
};
use wtm_runtime::template::TEMPLATE_REV;

/// The first profile revision.
pub const FIRST_REV: u32 = 1;

/// How long an upgrade waits for a server it started to be gone.
const SERVER_GONE: Duration = Duration::from_secs(15);

/// The AeDebug key in the native (64-bit) and the 32-bit (`Wow6432Node`) registry view.
pub const AEDEBUG_KEYS: [&str; 2] = [
    "Software\\Microsoft\\Windows NT\\CurrentVersion\\AeDebug",
    "Software\\Wow6432Node\\Microsoft\\Windows NT\\CurrentVersion\\AeDebug",
];

/// Wine's global DLL overrides (`HKCU`; an empty value disables the module).
pub const DLL_OVERRIDES: &str = "Software\\Wine\\DllOverrides";

/// A Wine step a revision adds on top of its registry values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProfileStep {
    /// r3: `regsvr32 /s mscoree.dll`, wine-mono's support package (the .NET Framework and XNA
    /// setup keys), when the runtime ships wine-mono and the key is missing.
    MonoSupport,
}

impl ProfileStep {
    pub fn key(self) -> &'static str {
        match self {
            ProfileStep::MonoSupport => "mono-support",
        }
    }
}

fn sz(s: &str) -> Option<RegData> {
    Some(RegData::Sz(s.to_owned()))
}

fn op(hive: Hive, key: &str, value: &str, data: Option<RegData>) -> RegOp {
    RegOp {
        hive,
        key: key.into(),
        value: value.into(),
        data,
    }
}

/// The whole registry profile of revision `rev` (a revision below [`FIRST_REV`] reads as the
/// first, one above [`TEMPLATE_REV`] as the current one).
pub fn ops_at(rev: u32) -> Vec<RegOp> {
    let mut ops = Vec::new();
    // Both views: a 32-bit process reads the `Wow6432Node` one. r1-r3 wrote `Auto=0`, which makes
    // Wine ask before it starts a debugger (see the module docs, r4).
    let auto = if rev >= 4 { "1" } else { "0" };
    for key in AEDEBUG_KEYS {
        ops.push(op(Hive::System, key, "Auto", sz(auto)));
        ops.push(op(Hive::System, key, "Debugger", None));
    }
    let disabled: &[&str] = if rev >= 4 {
        &["winemenubuilder.exe", "winedbg.exe"]
    } else {
        &["winemenubuilder.exe"]
    };
    for dll in disabled {
        ops.push(op(Hive::User, DLL_OVERRIDES, dll, sz("")));
    }
    // The `Global` native-feel defaults of §11.4, written out so every lane starts from the same
    // values whatever its Mac Driver defaults are; the planner emits these keys only when a layer
    // above `Global` changes them (contract-changes WP-1.3b item 9). r1 wrote only the Option keys.
    let mac: &[(&str, &str)] = if rev >= 2 {
        &[
            ("LeftOptionIsAlt", "y"),
            ("RightOptionIsAlt", "y"),
            ("LeftCommandIsCtrl", "n"),
            ("RightCommandIsCtrl", "n"),
            ("RetinaMode", "n"),
        ]
    } else {
        &[("LeftOptionIsAlt", "y"), ("RightOptionIsAlt", "y")]
    };
    for (v, d) in mac {
        ops.push(op(Hive::User, "Software\\Wine\\Mac Driver", v, sz(d)));
    }
    if rev >= 2 {
        ops.push(op(
            Hive::User,
            "Control Panel\\Desktop",
            "LogPixels",
            Some(RegData::Dword(96)),
        ));
    }
    ops
}

/// The Wine steps revision `rev` adds over the one before it.
pub fn steps_added_by(rev: u32) -> Vec<ProfileStep> {
    match rev {
        3 => vec![ProfileStep::MonoSupport],
        _ => Vec::new(),
    }
}

fn same_value(a: &RegOp, b: &RegOp) -> bool {
    a.hive == b.hive && a.key.eq_ignore_ascii_case(&b.key) && a.value.eq_ignore_ascii_case(&b.value)
}

/// What brings a prefix from profile `from` to profile `to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileDelta {
    pub from: u32,
    pub to: u32,
    /// Values `to` writes or changes, then values `from` wrote that `to` does not (`data: None`).
    pub ops: Vec<RegOp>,
    /// The steps of the revisions after `from`, up to `to`.
    pub steps: Vec<ProfileStep>,
}

impl ProfileDelta {
    pub fn is_noop(&self) -> bool {
        self.ops.is_empty() && self.steps.is_empty()
    }
}

/// The delta from revision `from` to `to`. Going back is refused: a prefix of a newer build keeps
/// its profile ([`upgrade`] leaves it alone).
pub fn delta(from: u32, to: u32) -> Result<ProfileDelta, PrefixError> {
    if from > to {
        return Err(PrefixError::InvalidInput(format!(
            "profile r{from} is newer than r{to}; a profile is never taken back"
        )));
    }
    let (old, new) = (ops_at(from), ops_at(to));
    let mut ops: Vec<RegOp> = new
        .iter()
        .filter(|n| !old.iter().any(|o| same_value(o, n) && o.data == n.data))
        .cloned()
        .collect();
    ops.extend(
        old.iter()
            .filter(|o| o.data.is_some() && !new.iter().any(|n| same_value(o, n)))
            .map(|o| RegOp {
                data: None,
                ..o.clone()
            }),
    );
    let steps = (from + 1..=to).flat_map(steps_added_by).collect();
    Ok(ProfileDelta {
        from,
        to,
        ops,
        steps,
    })
}

/// The value the profile of revision `rev` writes for `r`'s hive, key and value name (`None`: it
/// writes none, or deletes it).
pub fn value_at(rev: u32, r: &RegOp) -> Option<RegData> {
    ops_at(rev)
        .into_iter()
        .find(|p| same_value(p, r))
        .and_then(|p| p.data)
}

/// What one step did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepOutcome {
    /// Done (for [`ProfileStep::MonoSupport`]: the setup key is there now).
    Done,
    /// Nothing to do (the runtime ships no wine-mono, or the key is there already).
    NotNeeded,
    /// It ran and failed, or could not run: a warning, as in `BuildTemplate` (step 2b).
    Failed(String),
}

/// What [`upgrade`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Upgrade {
    /// The prefix has the current profile, or a newer one (from a newer build).
    Current,
    Applied {
        from: u32,
        to: u32,
        /// Registry values written or deleted.
        values: usize,
        /// Values left alone because an applied op of the prefix sets them.
        kept: usize,
        /// Values left alone because the prefix holds one its old revision never wrote (the
        /// user's own).
        own: usize,
        /// The values went through the running server (`reg_import`).
        online: bool,
        steps: Vec<(ProfileStep, StepOutcome)>,
    },
}

/// Brings `prefix` (bound to `rt`) to the current profile (see the module docs). The caller holds
/// the prefix lock; `host` has the prefix attached or can attach it. `deadline` bounds each step.
pub async fn upgrade(
    prefix: &mut InstalledPrefix,
    rt: &InstalledRuntime,
    host: &dyn PrefixProcesses,
    deadline: Duration,
) -> Result<Upgrade, PrefixError> {
    let from = prefix.meta.profile_rev;
    if from >= TEMPLATE_REV {
        return Ok(Upgrade::Current);
    }
    let d = delta(from, TEMPLATE_REV)?;
    let applied: Vec<&RegOp> = prefix
        .meta
        .applied
        .ops
        .iter()
        .filter_map(|o| match o {
            PrefixOp::Registry(r) => Some(r),
            _ => None,
        })
        .collect();
    let (ops, kept): (Vec<RegOp>, Vec<RegOp>) = d
        .ops
        .into_iter()
        .partition(|o| !applied.iter().any(|a| same_value(a, o)));
    let pfx = prefix.pfx.as_path().to_path_buf();
    let online = server::server_running(&pfx);
    let (ops, own) = not_the_users(&pfx, from, ops, online)?;
    if !ops.is_empty() {
        if online {
            let ops: Vec<PrefixOp> = ops.iter().cloned().map(PrefixOp::Registry).collect();
            host.attach(prefix, rt).await?;
            host.reg_import(&prefix.meta.id, &ops).await?;
        } else {
            hive::edit_offline(&pfx, &ops, hive::now_secs())?;
        }
    }
    let mut steps = Vec::new();
    for step in d.steps {
        let outcome = match step {
            ProfileStep::MonoSupport => mono_support(prefix, rt, host, deadline).await,
        };
        steps.push((step, outcome));
    }
    prefix.meta.profile_rev = d.to;
    layout::write_meta(prefix)?;
    Ok(Upgrade::Applied {
        from,
        to: d.to,
        values: ops.len(),
        kept: kept.len(),
        own,
        online,
        steps,
    })
}

/// Of `ops` (a delta from revision `from`), the ones to apply, and how many were left alone as
/// the user's: a value is written only where the hive has none or still holds `from`'s value, and
/// deleted only where it still holds `from`'s value; one the hive already holds is dropped. The
/// hives on disk are read; when one cannot be read while a server runs (it may be mid-save),
/// every op is applied as before.
fn not_the_users(
    pfx: &Path,
    from: u32,
    ops: Vec<RegOp>,
    online: bool,
) -> Result<(Vec<RegOp>, usize), PrefixError> {
    let mut hives: Vec<(Hive, hive::OfflineHive)> = Vec::new();
    for h in [Hive::User, Hive::System] {
        if !ops.iter().any(|o| o.hive == h) {
            continue;
        }
        match hive::OfflineHive::load(&hive::hive_path(pfx, h)) {
            Ok(x) => hives.push((h, x)),
            Err(_) if online => return Ok((ops, 0)),
            Err(e) => return Err(e.into()),
        }
    }
    let mut own = 0;
    let mut out = Vec::new();
    for o in ops {
        let now = hives
            .iter()
            .find(|(h, _)| *h == o.hive)
            .and_then(|(_, x)| x.get(&o.key, &o.value));
        if now == o.data {
            continue;
        }
        let old = value_at(from, &o);
        let ours = match &o.data {
            Some(_) => now.is_none() || now == old,
            None => now == old,
        };
        if ours {
            out.push(o);
        } else {
            own += 1;
        }
    }
    Ok((out, own))
}

/// [`ProfileStep::MonoSupport`] on a live prefix: `regsvr32 /s mscoree.dll` through the host
/// when the runtime ships wine-mono and the setup key is missing. A server this step started is
/// ended and waited for, so the launch after it starts its own; a running one (the Steam client's)
/// is left as it is.
async fn mono_support(
    prefix: &InstalledPrefix,
    rt: &InstalledRuntime,
    host: &dyn PrefixProcesses,
    deadline: Duration,
) -> StepOutcome {
    let pfx = prefix.pfx.as_path();
    if !template::ships_mono(rt) || template::has_mono_support(pfx) {
        return StepOutcome::NotNeeded;
    }
    let started_server = !server::server_running(pfx);
    let run = async {
        let handle = host.attach(prefix, rt).await?;
        let program = wtm_model::DosPath::new("C:\\windows\\system32\\regsvr32.exe")
            .map_err(|e| PrefixError::InvalidInput(e.to_string()))?;
        let out = host
            .run_tool(
                &handle,
                WineTool::Exe {
                    program,
                    args: vec!["/s".into(), "mscoree.dll".into()],
                },
                deadline,
            )
            .await;
        if started_server {
            let stopped = host
                .stop(&prefix.meta.id, StopTarget::All, StopMode::Kill)
                .await;
            wait_server_gone(pfx).await?;
            stopped?;
        }
        Ok::<_, PrefixError>(out?)
    };
    match run.await {
        Ok(out) if out.timed_out || out.code != 0 => StepOutcome::Failed(format!(
            "regsvr32 mscoree.dll: code {}, timed out: {}",
            out.code, out.timed_out
        )),
        // While a server runs the hive file on disk may not have the key yet.
        Ok(_) if !started_server || template::has_mono_support(pfx) => StepOutcome::Done,
        Ok(_) => StepOutcome::Failed("no .NET Framework 4 setup key afterwards".into()),
        Err(e) => StepOutcome::Failed(e.to_string()),
    }
}

async fn wait_server_gone(pfx: &Path) -> Result<(), PrefixError> {
    let start = Instant::now();
    while server::server_running(pfx) {
        if start.elapsed() > SERVER_GONE {
            return Err(PrefixError::ServerRunning(pfx.display().to_string()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
