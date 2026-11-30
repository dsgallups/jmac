//! `catalog/redists.toml` (owner: Compat team; ARCHITECTURE §6, §12.2 step 6): the checks
//! `recipe lint` runs on it, and the matching rule `wtm-pe`'s scan applies to a depot's files.
//!
//! The scan maps every installer under `_CommonRedist/` to the **first** entry whose
//! `common_redist` glob matches it, and every process `installscript.vdf` runs from elsewhere to
//! the first entry that lists its file name. Both are first-match, so the catalog must keep them
//! unambiguous: a glob is lowercase and relative to `_CommonRedist/`, and a file name is listed by
//! one entry at most. WP-3.1's dependencies stage turns each matched id into a `RedistStep` (the
//! game's own installer, `args`, `done_if`, `deadline`), runs `.msi` installers as
//! `msiexec /i <file> <args>`, and skips a step whose `done_if` checks all pass. An empty
//! `done_if` would always pass, so lint refuses it.

use crate::problem::Problem;
use crate::vocab::is_kebab;
use std::collections::BTreeMap;
use wtm_model::RegExpect;
use wtm_model::catalog::{RedistEntry, RedistsFile};

/// How problems name the file.
pub const FILE: &str = "catalog/redists.toml";

/// The shortest and longest installer deadline lint accepts (milliseconds).
pub const DEADLINE_MS: (u64, u64) = (10_000, 3_600_000);

/// Switches that make an installer silent (case-insensitive). An allowed entry without one is
/// reported: an installer that shows its UI waits for a click nobody gives until its deadline.
pub const SILENT_SWITCHES: &[&str] = &[
    "/q",
    "/quiet",
    "/qn",
    "/passive",
    "/s",
    "/silent",
    "/verysilent",
];

/// How an entry's installers run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallerKind {
    /// The installer itself, with `args`.
    Exe,
    /// `msiexec /i <file>` with `args`.
    Msi,
}

/// The kind of an installer by its file name or glob (`.exe` / `.msi`, any case).
pub fn installer_kind(name: &str) -> Option<InstallerKind> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        Some(InstallerKind::Exe)
    } else if lower.ends_with(".msi") {
        Some(InstallerKind::Msi)
    } else {
        None
    }
}

/// The kind of every installer an entry names, when they agree (lint refuses an entry whose
/// installers disagree, or that names none).
pub fn entry_kind(e: &RedistEntry) -> Option<InstallerKind> {
    let mut kinds = e
        .common_redist
        .iter()
        .chain(&e.installscript)
        .map(|n| installer_kind(n));
    let first = kinds.next()??;
    kinds.all(|k| k == Some(first)).then_some(first)
}

/// `wtm-pe`'s glob rule (`wtm_pe::files::glob_match`): `*` matches any run of characters except
/// `/`; everything else matches itself. Both sides are compared lowercased.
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

/// Every entry whose `common_redist` globs match `rel`, a path below `_CommonRedist/`
/// (`vcredist/2022/VC_redist.x64.exe`, `\` or `/`, any case). The scan takes the first; a
/// consistent catalog has at most one.
pub fn matching<'a>(entries: &'a [RedistEntry], rel: &str) -> Vec<&'a RedistEntry> {
    let rel = rel.replace('\\', "/");
    entries
        .iter()
        .filter(|e| e.common_redist.iter().any(|p| glob_match(p, &rel)))
        .collect()
}

/// Every entry that lists `name` (a process's file name) in `installscript`, any case. The scan
/// takes the first; a consistent catalog has at most one.
pub fn by_installscript<'a>(entries: &'a [RedistEntry], name: &str) -> Vec<&'a RedistEntry> {
    entries
        .iter()
        .filter(|e| e.installscript.iter().any(|n| n.eq_ignore_ascii_case(name)))
        .collect()
}

/// The checks on `catalog/redists.toml` (errors unless noted):
/// - `id` kebab-case and unique (`Catalog::validate` also checks uniqueness), `name` non-empty;
/// - an entry names an installer (a glob or a file name); globs are lowercase, relative to
///   `_CommonRedist/`, use `/` and no `..`, and end in `.exe` or `.msi`; `installscript` items are
///   bare `.exe`/`.msi` file names; an entry's installers are all `.exe` or all `.msi`;
/// - no glob and no file name is listed twice across entries (the scan is first-match);
/// - `args` non-empty, with a silent switch (a warning when none of [`SILENT_SWITCHES`] is there);
///   an `.msi` entry's `args` do not contain `/i` (the runner adds `msiexec /i <file>`);
/// - `done_if` non-empty (an empty list always passes); each key hive-relative, with `\`
///   separators, no root (`HKLM\`) and no empty part; a value name on `exists`, `equals` and
///   `non-zero` checks is optional (empty = the key's default value);
/// - `deadline` within [`DEADLINE_MS`].
pub fn check(file: &RedistsFile) -> Vec<Problem> {
    let mut out = Vec::new();
    let err = |out: &mut Vec<Problem>, id: &str, m: String| {
        out.push(Problem::error(FILE, format!("redist `{id}`: {m}")));
    };
    let mut ids: BTreeMap<&str, usize> = BTreeMap::new();
    let mut globs: BTreeMap<String, &str> = BTreeMap::new();
    let mut names: BTreeMap<String, &str> = BTreeMap::new();
    for (i, e) in file.redists.iter().enumerate() {
        let id = e.id.as_str();
        if !is_kebab(id) {
            err(
                &mut out,
                id,
                "id is not kebab-case (`vcrun2022-x64`)".into(),
            );
        }
        if let Some(first) = ids.insert(id, i) {
            err(
                &mut out,
                id,
                format!("id is also used by entry {first} (ids are unique)"),
            );
        }
        if e.name.trim().is_empty() {
            err(
                &mut out,
                id,
                "name is empty (the game page shows \"Needs: <name>\")".into(),
            );
        }
        if e.common_redist.is_empty() && e.installscript.is_empty() {
            err(
                &mut out,
                id,
                "names no installer: list a common_redist glob or an installscript file name"
                    .into(),
            );
        }
        for p in &e.common_redist {
            if let Some(why) = bad_glob(p) {
                err(&mut out, id, format!("common_redist `{p}`: {why}"));
            }
            if let Some(other) = globs.insert(p.to_ascii_lowercase(), id)
                && other != id
            {
                err(
                    &mut out,
                    id,
                    format!(
                        "common_redist `{p}` is also listed by `{other}` (the scan takes the first)"
                    ),
                );
            }
        }
        for n in &e.installscript {
            if n.contains(['/', '\\']) || n.trim() != n || n.is_empty() {
                err(
                    &mut out,
                    id,
                    format!("installscript `{n}` is not a bare file name"),
                );
            } else if installer_kind(n).is_none() {
                err(
                    &mut out,
                    id,
                    format!("installscript `{n}` is not an .exe or .msi"),
                );
            }
            if let Some(other) = names.insert(n.to_ascii_lowercase(), id)
                && other != id
            {
                err(
                    &mut out,
                    id,
                    format!(
                        "installscript `{n}` is also listed by `{other}` (the scan matches by name \
                         and takes the first; list a shared name nowhere)"
                    ),
                );
            }
        }
        let kinds: Vec<InstallerKind> = e
            .common_redist
            .iter()
            .chain(&e.installscript)
            .filter_map(|n| installer_kind(n))
            .collect();
        if kinds.windows(2).any(|w| w[0] != w[1]) {
            err(
                &mut out,
                id,
                "mixes .exe and .msi installers, whose silent arguments differ (split the entry)"
                    .into(),
            );
        }
        if e.args.is_empty() {
            err(
                &mut out,
                id,
                "args is empty: the installer would show its UI".into(),
            );
        } else if !e.args.iter().any(|a| {
            SILENT_SWITCHES.iter().any(|s| {
                a.eq_ignore_ascii_case(s) || a.to_ascii_lowercase().starts_with(&format!("{s}:"))
            })
        }) {
            out.push(Problem::warning(
                FILE,
                format!(
                    "redist `{id}`: args {:?} has no silent switch ({})",
                    e.args,
                    SILENT_SWITCHES.join(", ")
                ),
            ));
        }
        if kinds.first() == Some(&InstallerKind::Msi)
            && e.args
                .iter()
                .any(|a| a.eq_ignore_ascii_case("/i") || a.eq_ignore_ascii_case("/package"))
        {
            err(
                &mut out,
                id,
                "an .msi entry's args must not contain /i: the runner runs `msiexec /i <file> <args>`"
                    .into(),
            );
        }
        if e.done_if.is_empty() {
            err(
                &mut out,
                id,
                "done_if is empty: an empty list always passes, so the step would never run".into(),
            );
        }
        for (j, c) in e.done_if.iter().enumerate() {
            if let Some(why) = bad_key(&c.key) {
                err(&mut out, id, format!("done_if[{j}].key `{}`: {why}", c.key));
            }
            if c.expect == RegExpect::Absent {
                out.push(Problem::warning(
                    FILE,
                    format!(
                        "redist `{id}`: done_if[{j}] expects `absent`: the step is then skipped \
                         when a value is missing, the opposite of an install check"
                    ),
                ));
            }
        }
        let (lo, hi) = DEADLINE_MS;
        if e.deadline.0 < lo || e.deadline.0 > hi {
            err(
                &mut out,
                id,
                format!("deadline {} ms is outside {lo}..={hi} ms", e.deadline.0),
            );
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Why `p` is not a usable `common_redist` glob.
fn bad_glob(p: &str) -> Option<&'static str> {
    if p.is_empty() {
        return Some("empty");
    }
    if p.contains('\\') {
        return Some("use `/` separators");
    }
    if p.bytes().any(|c| c.is_ascii_uppercase()) {
        return Some("globs are lowercase (the scan lowercases paths)");
    }
    if p.starts_with('/') || p.split('/').any(|part| part.is_empty() || part == "..") {
        return Some("a relative path with no empty or `..` part");
    }
    if p.starts_with("_commonredist/") {
        return Some("globs are relative to `_CommonRedist/`");
    }
    if p.contains("**") {
        return Some("`*` never crosses `/`; `**` means nothing more");
    }
    if installer_kind(p).is_none() {
        return Some("an installer glob ends in .exe or .msi");
    }
    None
}

/// Why `key` is not a hive-relative registry key.
fn bad_key(key: &str) -> Option<&'static str> {
    if key.contains('/') {
        return Some("registry keys use `\\`");
    }
    if key.starts_with('\\') || key.ends_with('\\') || key.split('\\').any(str::is_empty) {
        return Some("no leading, trailing or doubled `\\`");
    }
    let root = key.split('\\').next().unwrap_or("").to_ascii_uppercase();
    if root.starts_with("HKEY_") || matches!(root.as_str(), "HKLM" | "HKCU" | "HKU" | "HKCR") {
        return Some("keys are relative to the hive (`hive = \"system\"` is HKLM)");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{Hive, Millis, RegCheck, RegData};

    fn entry(id: &str, common: &[&str], script: &[&str], args: &[&str]) -> RedistEntry {
        RedistEntry {
            id: id.into(),
            name: format!("{id} redist"),
            common_redist: common.iter().map(|s| (*s).into()).collect(),
            installscript: script.iter().map(|s| (*s).into()).collect(),
            args: args.iter().map(|s| (*s).into()).collect(),
            done_if: vec![RegCheck {
                hive: Hive::System,
                key: r"Software\X".into(),
                value: "Installed".into(),
                expect: RegExpect::Equals(RegData::Dword(1)),
            }],
            deadline: Millis(300_000),
            allow: true,
            winetricks: None,
        }
    }

    fn messages(entries: Vec<RedistEntry>) -> Vec<String> {
        check(&RedistsFile {
            schema: 1,
            redists: entries,
        })
        .into_iter()
        .map(|p| format!("{}: {}", p.level.key(), p.message))
        .collect()
    }

    #[test]
    fn globs_follow_the_scan() {
        assert!(glob_match(
            "vcredist/*/vc_redist.x64.exe",
            "vcredist/2022/VC_redist.x64.exe"
        ));
        assert!(!glob_match(
            "vcredist/*/vc_redist.x64.exe",
            "vcredist/2022/x/vc_redist.x64.exe"
        ));
        assert!(glob_match(
            "physx/*/physx-*-systemsoftware*.msi",
            "PhysX/9.13.0604/PhysX-9.13.0604-SystemSoftware-Legacy.msi"
        ));
        assert!(!glob_match("a*c", "ab/c"));
        let cat = [
            entry("a", &["x/*/a.exe"], &["A.exe"], &["/q"]),
            entry("b", &["x/2/b.exe"], &[], &["/q"]),
        ];
        assert_eq!(matching(&cat, r"x\1\A.EXE").len(), 1);
        assert!(matching(&cat, "x/2/c.exe").is_empty());
        assert_eq!(by_installscript(&cat, "a.exe")[0].id, "a");
        assert_eq!(entry_kind(&cat[0]), Some(InstallerKind::Exe));
    }

    #[test]
    fn a_consistent_entry_passes() {
        assert_eq!(
            messages(vec![entry(
                "vcrun2022-x64",
                &["vcredist/*/vc_redist.x64.exe"],
                &["VC_redist.x64.exe"],
                &["/install", "/quiet"]
            )]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn each_mistake_is_reported() {
        let mut empty_checks = entry("e", &["e/e.exe"], &[], &["/q"]);
        empty_checks.done_if.clear();
        let mut rooted = entry("r", &["r/r.exe"], &[], &["/q"]);
        rooted.done_if[0].key = r"HKLM\Software\X".into();
        let mut slow = entry("s", &["s/s.exe"], &[], &["/q"]);
        slow.deadline = Millis(5);
        let mut absent = entry("t", &["t/t.exe"], &[], &["/q"]);
        absent.done_if[0].expect = RegExpect::Absent;
        let m = messages(vec![
            entry("Bad_Id", &["_CommonRedist/x.exe"], &[], &["/q"]),
            entry("none", &[], &[], &["/q"]),
            entry("upper", &["DirectX/x.exe"], &[], &["/q"]),
            entry("cab", &["directx/x.cab"], &[], &["/q"]),
            entry("dup1", &["d/d.exe"], &["D.exe"], &["/q"]),
            entry("dup2", &["d/d.exe"], &["d.EXE"], &["/q"]),
            entry("mixed", &["m/m.exe", "m/m.msi"], &[], &["/q"]),
            entry("loud", &["l/l.exe"], &[], &["/norestart"]),
            entry("noargs", &["n/n.exe"], &[], &[]),
            entry("msi", &["i/i.msi"], &[], &["/i", "/quiet"]),
            entry("path", &[], &[r"redist\x.exe"], &["/q"]),
            empty_checks,
            rooted,
            slow,
            absent,
        ]);
        let has = |needle: &str| {
            assert!(
                m.iter().any(|x| x.contains(needle)),
                "{needle:?} not in {m:#?}"
            );
        };
        has("error: redist `Bad_Id`: id is not kebab-case");
        has("`_CommonRedist/x.exe`: globs are lowercase");
        has("redist `none`: names no installer");
        has("`DirectX/x.exe`: globs are lowercase");
        has("`directx/x.cab`: an installer glob ends in .exe or .msi");
        has("common_redist `d/d.exe` is also listed by `dup1`");
        has("installscript `d.EXE` is also listed by `dup1`");
        has("redist `mixed`: mixes .exe and .msi");
        has("warning: redist `loud`: args");
        has("redist `noargs`: args is empty");
        has("redist `msi`: an .msi entry's args must not contain /i");
        has(r"installscript `redist\x.exe` is not a bare file name");
        has("redist `e`: done_if is empty");
        has(r"done_if[0].key `HKLM\Software\X`: keys are relative to the hive");
        has("redist `s`: deadline 5 ms is outside");
        has("warning: redist `t`: done_if[0] expects `absent`");
        let rel = messages(vec![entry("rel", &["_commonredist/x.exe"], &[], &["/q"])]);
        assert!(
            rel.iter()
                .any(|x| x.contains("relative to `_CommonRedist/`")),
            "{rel:#?}"
        );
    }
}
