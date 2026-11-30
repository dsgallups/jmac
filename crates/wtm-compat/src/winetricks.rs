//! The winetricks allowlist (ARCHITECTURE §14 "winetricks", §12.2 step 6; M4 contracts A13): the
//! verbs wintomac may run, and the checks that keep `catalog/winetricks.toml`, the payloads it
//! names in `catalog/components.toml` and the pinned script in step.
//!
//! - **The script** is `catalog/components.toml`'s `component/winetricks-20260125`
//!   (LGPL-2.1-or-later, sha256-pinned). **The verbs** are `catalog/winetricks.toml`'s, and
//!   [`vocab::WINETRICKS_VERBS`] names the same ones (a test keeps them equal), so the build
//!   script and the lint without a catalog know them too.
//! - **The payloads** of each verb are ordinary `components.toml` artifacts (`format = "file"`,
//!   sha256-pinned; Microsoft's, NVIDIA's and Creative's installers are
//!   `redistributable = false`). The core fetches them through `wtm-fetch` into winetricks' cache
//!   before it runs a verb, and the supervisor refuses to start the script while one is missing,
//!   so winetricks never downloads anything itself. [`check_script`] proves that each verb's
//!   payloads are exactly the `w_download` lines of the pinned script (URL and sha256), so a script
//!   bump that changes a payload fails a test.
//! - **What the allowlist covers:** what a depot does not ship (§12.2 step 6): the Visual C++
//!   2005–2013 runtimes, PhysX, OpenAL and `d3dcompiler_47` (protonfixes' most used verb, research
//!   05 §2). A verb is listed only if it needs nothing a Mac lacks: winetricks extracts most
//!   DirectX, font and VC++ 2015+ payloads with `cabextract` or `7z`, which macOS does not ship
//!   and wintomac does not bundle (decision U5 is open), so those stay off ([`NEEDS_CABEXTRACT`]
//!   names the common ones, for the importer's TODO notes).
//! - **macOS-tested.** `WinetricksVerb.macos_tested` is set once a verb has run on macOS through
//!   the product and worked. Until then a hand-written recipe may not name it (`recipe lint`
//!   with the catalog), an imported draft may (it changes nothing), and the core's stage refuses
//!   to run it.
//!
//! Self-contained (std and `wtm_model`'s catalog types, plus the sibling `vocab` through
//! `crate::`), because `build.rs` compiles it through `#[path]`.

use crate::vocab;
use wtm_model::catalog::{ArchiveFormat, Catalog};

/// The catalog component that pins the script.
pub const COMPONENT: &str = "component/winetricks-20260125";
/// The pinned release.
pub const VERSION: &str = "20260125";

/// Common verbs that need `cabextract` or `7z` in the pinned script (so not on the allowlist yet).
pub const NEEDS_CABEXTRACT: &[&str] = &[
    "arial",
    "corefonts",
    "courier",
    "d3dcompiler_42",
    "d3dcompiler_43",
    "d3dx10",
    "d3dx11_43",
    "d3dx9",
    "d3dx9_43",
    "directplay",
    "gdiplus",
    "l3codecx",
    "lucida",
    "mfc42",
    "msxml3",
    "quartz",
    "tahoma",
    "trebuchet",
    "vcrun2019",
    "vcrun2022",
    "verdana",
    "wmp9",
    "xact",
    "xact_x64",
    "xinput",
];

/// Whether `name` is on the allowlist.
pub fn allowed(name: &str) -> bool {
    vocab::WINETRICKS_VERBS.contains(&name)
}

/// Why `name` is not on the allowlist (`None` when it is), for lint and import messages.
pub fn refusal(name: &str) -> Option<String> {
    if allowed(name) {
        return None;
    }
    Some(if NEEDS_CABEXTRACT.contains(&name) {
        format!(
            "`{name}` needs cabextract or 7z, which macOS does not ship and jmac does not \
             bundle yet"
        )
    } else {
        format!(
            "`{name}` is not on the macOS allowlist ({})",
            names().join(", ")
        )
    })
}

/// The allowlisted names, sorted.
pub fn names() -> Vec<&'static str> {
    vocab::WINETRICKS_VERBS.to_vec()
}

/// One verb's pinned payloads as the catalog records them: `(URL, sha256)` of each artifact.
pub fn catalog_pins(c: &Catalog, verb: &str) -> Option<Vec<(String, String)>> {
    let v = c.winetricks.verb(verb)?;
    Some(
        v.payloads
            .iter()
            .filter_map(|id| c.components.components.iter().find(|a| &a.id == id))
            .filter_map(|a| {
                a.archive
                    .urls
                    .first()
                    .map(|u| (u.clone(), a.archive.sha256.to_string()))
            })
            .collect(),
    )
}

/// The checks across `catalog/winetricks.toml`, its payloads in `catalog/components.toml` and the
/// allowlist (`recipe lint` of a whole root, with the catalog). Each line is one problem.
pub fn check_catalog(c: &Catalog) -> Vec<String> {
    let mut p = Vec::new();
    let listed: Vec<&str> = c.winetricks.verbs.iter().map(|v| v.verb.as_str()).collect();
    for v in vocab::WINETRICKS_VERBS {
        if !listed.contains(v) {
            p.push(format!(
                "`{v}` is on the allowlist (vocab::WINETRICKS_VERBS) but not in catalog/winetricks.toml"
            ));
        }
    }
    for v in &c.winetricks.verbs {
        let name = v.verb.as_str();
        if !allowed(name) {
            p.push(format!(
                "`{name}` is in catalog/winetricks.toml but not on the allowlist \
                 (vocab::WINETRICKS_VERBS)"
            ));
        }
        if v.payloads.is_empty() {
            p.push(format!("`{name}`: no payload is pinned"));
        }
        let mut names: Vec<String> = Vec::new();
        for id in &v.payloads {
            let Some(a) = c.components.components.iter().find(|a| &a.id == id) else {
                p.push(format!(
                    "`{name}`: payload {id} is not in catalog/components.toml"
                ));
                continue;
            };
            if a.archive.format != ArchiveFormat::File {
                p.push(format!("`{name}`: payload {id} is not `format = \"file\"`"));
            }
            if a.onboarding || a.build_input || a.entry.is_some() {
                p.push(format!(
                    "`{name}`: payload {id} is a plain file (no onboarding, build_input or entry)"
                ));
            }
            match a.archive.urls.first() {
                Some(u) if u.starts_with("https://") => {
                    let file = u
                        .split(['?', '#'])
                        .next()
                        .and_then(|u| u.rsplit('/').next())
                        .unwrap_or_default()
                        .to_owned();
                    if names.contains(&file) {
                        p.push(format!("`{name}`: two payloads are named {file}"));
                    }
                    names.push(file);
                }
                _ => p.push(format!("`{name}`: payload {id} has no https URL")),
            }
        }
    }
    p
}

/// A shell function of the script: its name and body lines.
fn functions(script: &str) -> Vec<(&str, Vec<&str>)> {
    let mut out = Vec::new();
    let mut cur: Option<(&str, Vec<&str>)> = None;
    for line in script.lines() {
        match &mut cur {
            None => {
                if let Some(name) = line.strip_suffix("()").map(str::trim_end)
                    && !name.is_empty()
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    cur = Some((name, Vec::new()));
                }
            }
            Some((_, body)) => {
                if line.starts_with('}') {
                    if let Some(done) = cur.take() {
                        out.push(done);
                    }
                } else {
                    body.push(line);
                }
            }
        }
    }
    out
}

/// What the pinned script says about `verb`: the `(url, sha256)` of every `w_download` in
/// `load_<verb>()` and the helpers and verbs it calls, and the archive tools they use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptVerb {
    pub downloads: Vec<(String, String)>,
    /// `cabextract`, `7z`, `unrar` when a function in the closure calls `w_try_<tool>`.
    pub tools: Vec<&'static str>,
    pub calls: Vec<String>,
}

/// Reads `verb` out of the winetricks script's text; `None` when it has no `load_<verb>()`.
pub fn script_verb(script: &str, verb: &str) -> Option<ScriptVerb> {
    let funcs = functions(script);
    let body = |name: &str| funcs.iter().find(|(n, _)| *n == name).map(|(_, b)| b);
    let start = format!("load_{verb}");
    body(&start)?;
    let mut seen: Vec<String> = Vec::new();
    let mut todo = vec![start];
    let mut out = ScriptVerb::default();
    while let Some(f) = todo.pop() {
        if seen.contains(&f) {
            continue;
        }
        let Some(lines) = body(&f) else { continue };
        seen.push(f.clone());
        for line in lines {
            let words: Vec<&str> = line.split_whitespace().collect();
            for (i, w) in words.iter().enumerate() {
                match *w {
                    "w_download" | "w_download_to" => {
                        // w_download <url> <sha256> [file]; w_download_to <dir> <url> <sha256> …
                        let at = if *w == "w_download_to" { i + 2 } else { i + 1 };
                        if let (Some(url), Some(sha)) = (words.get(at), words.get(at + 1))
                            && sha.len() == 64
                            && sha.bytes().all(|b| b.is_ascii_hexdigit())
                        {
                            out.downloads.push(((*url).to_owned(), (*sha).to_owned()));
                        }
                    }
                    "w_call" => {
                        if let Some(v) = words.get(i + 1) {
                            let v = v.trim_matches('"');
                            out.calls.push(v.to_owned());
                            todo.push(format!("load_{v}"));
                        }
                    }
                    "w_try_cabextract" => push_tool(&mut out.tools, "cabextract"),
                    "w_try_7z" => push_tool(&mut out.tools, "7z"),
                    "w_try_unrar" => push_tool(&mut out.tools, "unrar"),
                    _ if w.starts_with("helper_") => {
                        let h: String = w
                            .chars()
                            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                            .collect();
                        todo.push(h);
                    }
                    _ => {}
                }
            }
        }
    }
    Some(out)
}

fn push_tool(v: &mut Vec<&'static str>, t: &'static str) {
    if !v.contains(&t) {
        v.push(t);
    }
}

/// Checks `pins` (each verb with its `(URL, sha256)` payloads, [`catalog_pins`]) against the
/// pinned script's text: every verb exists, uses no archive tool a Mac lacks, and downloads
/// exactly the payloads recorded. Empty = consistent.
pub fn check_script(script: &str, pins: &[(String, Vec<(String, String)>)]) -> Vec<String> {
    let mut p = Vec::new();
    for (verb, payloads) in pins {
        let Some(s) = script_verb(script, verb) else {
            p.push(format!("{verb}: no load_{verb}() in the script"));
            continue;
        };
        if !s.tools.is_empty() {
            p.push(format!("{verb}: needs {}", s.tools.join(", ")));
        }
        let mut want = payloads.clone();
        let mut got = s.downloads.clone();
        want.sort();
        got.sort();
        if want != got {
            p.push(format!(
                "{verb}: the script downloads {got:?}, the catalog pins {want:?}"
            ));
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allowlist_is_sorted_and_needs_no_archive_tool() {
        let n = names();
        let mut sorted = n.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(n, sorted);
        assert!(!n.is_empty());
        for v in &n {
            assert!(!NEEDS_CABEXTRACT.contains(v), "{v}");
            assert!(refusal(v).is_none(), "{v}");
        }
        assert!(refusal("vcrun2022").unwrap().contains("cabextract"));
        assert!(refusal("dotnet48").unwrap().contains("allowlist"));
        assert!(allowed("physx") && !allowed("vcrun2022"));
    }

    /// A miniature of the script's shape: functions, helpers, `w_call`, tools.
    const SCRIPT: &str = "\
#!/bin/sh
helper_dx()
{
    w_download https://example.invalid/dx.exe 1111111111111111111111111111111111111111111111111111111111111111
    w_try_cabextract -d x y
}

load_good()
{
    w_download https://example.invalid/a.exe aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
    if [ \"${W_ARCH}\" = \"win64\" ]; then
        w_download https://example.invalid/b.exe bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb b.exe
    fi
    w_call other
}

load_other()
{
    w_download_to dir https://example.invalid/c.zip cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc
}

load_dx()
{
    helper_dx
}
";

    #[test]
    fn the_script_reader_follows_calls_and_helpers() {
        let g = script_verb(SCRIPT, "good").unwrap();
        assert_eq!(g.calls, ["other"]);
        assert!(g.tools.is_empty());
        assert_eq!(
            g.downloads
                .iter()
                .map(|(u, _)| u.as_str())
                .collect::<Vec<_>>(),
            [
                "https://example.invalid/a.exe",
                "https://example.invalid/b.exe",
                "https://example.invalid/c.zip"
            ]
        );
        let dx = script_verb(SCRIPT, "dx").unwrap();
        assert_eq!(dx.tools, ["cabextract"]);
        assert_eq!(dx.downloads.len(), 1);
        assert!(script_verb(SCRIPT, "missing").is_none());
        let pins = vec![("missing".to_owned(), vec![])];
        assert_eq!(check_script(SCRIPT, &pins).len(), 1);
    }

    #[test]
    fn a_changed_payload_fails_the_check() {
        let a = ("https://example.invalid/a.exe".to_owned(), "a".repeat(64));
        let ok = format!("load_v()\n{{\n    w_download {} {}\n}}\n", a.0, a.1);
        let pins = vec![("v".to_owned(), vec![a.clone()])];
        assert!(check_script(&ok, &pins).is_empty());
        let changed = ok.replace(&a.1, &"0".repeat(64));
        assert!(check_script(&changed, &pins)[0].starts_with("v: the script downloads"));
        let tool = ok.replace("    w_download", "    w_try_cabextract x\n    w_download");
        assert!(
            check_script(&tool, &pins)
                .iter()
                .any(|e| e.contains("needs cabextract"))
        );
    }
}
