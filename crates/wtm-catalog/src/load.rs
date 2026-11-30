//! Parsing and validation of a catalog, shared by `build.rs` (which fails the build on any
//! problem) and the library (which loads the compiled-in copy, and in M6 a fetched one).
//!
//! This file is compiled twice, as `wtm_catalog::load` and as a module of the build script, so it
//! may only use `std`, `serde`, `toml`, `thiserror` and `wtm_model`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use wtm_model::catalog::{
    ArchiveSpec, Catalog, CatalogBlob, CatalogProblem, ChainStep, ComponentsFile, LaunchersFile,
    MacosFile, RedistsFile, RenderersFile, RuntimesFile, SelectionFile, SignatureClass,
    SignaturesFile, SteamFile, TestgamesFile, WinetricksFile,
};
use wtm_model::{CatalogRev, MacVersion, RendererKind, Tier, Verification};

/// The file that carries `rev = "YYYY-MM-DD.N"` (ARCHITECTURE §6 "catalog_rev").
pub const REV_FILE: &str = "rev.toml";

/// The directory, relative to `catalog/`, that holds Valve's client manifests by build.
pub const STEAM_CLIENT_DIR: &str = "steam-client";

/// Why a catalog could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    #[error("{0}: missing from the catalog")]
    MissingFile(String),
    #[error("{0}: not a catalog file (no catalog type reads it and steam.toml does not name it)")]
    UnknownFile(String),
    #[error("{file}: {message}")]
    Parse { file: String, message: String },
    #[error("the catalog has {} problem(s):\n{}", .0.len(), Listing(.0))]
    Invalid(Vec<CatalogProblem>),
}

struct Listing<'a>(&'a [CatalogProblem]);

impl fmt::Display for Listing<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, p) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "  {p}")?;
        }
        Ok(())
    }
}

/// A parsed, validated catalog and the Steam client manifests it names (by build).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub catalog: Catalog,
    pub manifests: BTreeMap<u32, String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RevFile {
    rev: CatalogRev,
}

/// Reads `rev.toml`.
pub fn parse_rev(text: &str) -> Result<CatalogRev, CatalogError> {
    toml::from_str::<RevFile>(text)
        .map(|r| r.rev)
        .map_err(|e| parse_error(REV_FILE, &e))
}

fn parse_error(file: &str, e: &toml::de::Error) -> CatalogError {
    CatalogError::Parse {
        file: file.to_owned(),
        message: e.to_string().trim_end().to_owned(),
    }
}

fn file<'a>(blob: &'a CatalogBlob, name: &str) -> Result<&'a str, CatalogError> {
    blob.files
        .get(name)
        .map(String::as_str)
        .ok_or_else(|| CatalogError::MissingFile(name.to_owned()))
}

fn typed<T: serde::de::DeserializeOwned>(
    blob: &CatalogBlob,
    name: &str,
) -> Result<T, CatalogError> {
    toml::from_str(file(blob, name)?).map_err(|e| parse_error(name, &e))
}

/// Parses every file of `blob` against the `wtm_model::catalog` types (`deny_unknown_fields`),
/// then runs [`Catalog::validate`] and [`extra_problems`].
///
/// Fails on the first missing, unknown or unparsable file; otherwise reports every validation
/// problem at once.
pub fn parse_blob(blob: &CatalogBlob) -> Result<Parsed, CatalogError> {
    for name in Catalog::FILES {
        file(blob, name)?;
    }
    let catalog = Catalog {
        rev: blob.rev.clone(),
        runtimes: typed::<RuntimesFile>(blob, "runtimes.toml")?,
        renderers: typed::<RenderersFile>(blob, "renderers.toml")?,
        selection: typed::<SelectionFile>(blob, "selection.toml")?,
        signatures: typed::<SignaturesFile>(blob, "signatures.toml")?,
        steam: typed::<SteamFile>(blob, "steam.toml")?,
        components: typed::<ComponentsFile>(blob, "components.toml")?,
        testgames: typed::<TestgamesFile>(blob, "testgames.toml")?,
        macos: typed::<MacosFile>(blob, "macos.toml")?,
        launchers: typed::<LaunchersFile>(blob, "launchers.toml")?,
        redists: typed::<RedistsFile>(blob, "redists.toml")?,
        winetricks: typed::<WinetricksFile>(blob, "winetricks.toml")?,
    };
    let named: BTreeSet<&str> = catalog
        .steam
        .builds
        .iter()
        .map(|b| b.manifest.as_str())
        .collect();
    if let Some(stray) = blob
        .files
        .keys()
        .find(|k| !Catalog::FILES.contains(&k.as_str()) && !named.contains(k.as_str()))
    {
        return Err(CatalogError::UnknownFile(stray.clone()));
    }
    let mut manifests = BTreeMap::new();
    for b in &catalog.steam.builds {
        if let Some(text) = blob.files.get(b.manifest.as_str()) {
            manifests.insert(b.build, text.clone());
        }
    }
    let mut problems = catalog.validate();
    problems.extend(extra_problems(&catalog, &manifests));
    if problems.is_empty() {
        Ok(Parsed { catalog, manifests })
    } else {
        Err(CatalogError::Invalid(problems))
    }
}

fn problem(file: &'static str, item: impl fmt::Display, text: impl Into<String>) -> CatalogProblem {
    CatalogProblem {
        file,
        item: item.to_string(),
        problem: text.into(),
    }
}

/// The checks `wtm-catalog` adds to [`Catalog::validate`] (`docs/design/interfaces/wtm-catalog.md`
/// lists them). `manifests` maps a `[[client_build]]` build to its manifest text, if present.
pub fn extra_problems(c: &Catalog, manifests: &BTreeMap<u32, String>) -> Vec<CatalogProblem> {
    let mut out = Vec::new();
    archive_problems(c, &mut out);
    runtime_problems(c, &mut out);
    renderer_problems(c, &mut out);
    signature_problems(c, &mut out);
    steam_problems(c, manifests, &mut out);
    out
}

fn archives(c: &Catalog) -> Vec<(&'static str, String, &ArchiveSpec, bool, bool)> {
    let mut v = Vec::new();
    for r in &c.runtimes.runtimes {
        v.push((
            "runtimes.toml",
            r.id.to_string(),
            &r.archive,
            r.onboarding,
            r.provenance.user_fetched,
        ));
    }
    for (f, list) in [
        ("renderers.toml", &c.renderers.artifacts),
        ("components.toml", &c.components.components),
        ("testgames.toml", &c.testgames.artifacts),
    ] {
        for a in list {
            v.push((
                f,
                a.id.to_string(),
                &a.archive,
                a.onboarding,
                a.provenance.user_fetched,
            ));
        }
    }
    v
}

fn archive_problems(c: &Catalog, out: &mut Vec<CatalogProblem>) {
    let mut urls = BTreeMap::new();
    for (file, id, a, onboarding, user_fetched) in archives(c) {
        match a.unpacked_size {
            None | Some(0) => out.push(problem(
                file,
                &id,
                "needs unpacked_size (the space preflight and the 1.5× expansion cap, §8.1)",
            )),
            Some(_) => {}
        }
        if let Some(d) = &a.first_seen
            && !is_date(d)
        {
            out.push(problem(
                file,
                &id,
                format!("first_seen {d:?} is not YYYY-MM-DD"),
            ));
        }
        if a.verification != Verification::Tofu && a.first_seen.is_some() {
            out.push(problem(
                file,
                &id,
                "first_seen belongs to tofu digests only",
            ));
        }
        if onboarding && user_fetched {
            out.push(problem(
                file,
                &id,
                "a user_fetched artifact is opt-in and cannot be part of onboarding",
            ));
        }
        for u in &a.urls {
            if let Some(other) = urls.insert(u.clone(), id.clone()) {
                out.push(problem(
                    file,
                    &id,
                    format!("URL {u} is also used by {other}"),
                ));
            }
        }
    }
}

fn runtime_problems(c: &Catalog, out: &mut Vec<CatalogProblem>) {
    for r in &c.runtimes.runtimes {
        if r.min_macos < MacVersion::FLOOR {
            out.push(problem(
                "runtimes.toml",
                &r.id,
                format!("min_macos {} is below the product floor 15.0", r.min_macos),
            ));
        }
        for req in &r.requires {
            if let Some(p) = c.runtimes.runtimes.iter().find(|o| o.id == req.artifact)
                && !p.caps.self_contained
            {
                out.push(problem(
                    "runtimes.toml",
                    &r.id,
                    format!(
                        "provider {} is not self_contained (no provider chains)",
                        p.id
                    ),
                ));
            }
        }
    }
}

fn renderer_problems(c: &Catalog, out: &mut Vec<CatalogProblem>) {
    let kinds: BTreeMap<&str, (RendererKind, Tier)> = c
        .renderers
        .renderers
        .iter()
        .map(|r| (r.id.as_str(), (r.kind, r.tier)))
        .collect();
    for r in &c.renderers.renderers {
        if let Some(icd) = &r.icd
            && !icd.as_str().ends_with(".json")
        {
            out.push(problem(
                "renderers.toml",
                &r.id,
                format!("icd {icd} is not a .json manifest"),
            ));
        }
        if r.icd.is_some() && r.kind != RendererKind::VulkanDriver {
            out.push(problem(
                "renderers.toml",
                &r.id,
                "only a vulkan-driver has an icd",
            ));
        }
        // Hard rule 2: the imported renderer (D3DMetal) is exactly the user-imported tier.
        if (r.kind == RendererKind::Imported) != (r.tier == Tier::UserImported) {
            out.push(problem(
                "renderers.toml",
                &r.id,
                "kind imported and tier user-imported go together",
            ));
        }
    }
    for row in &c.selection.rows {
        let item = format!(
            "{}/{}",
            row.api.as_str(),
            row.bitness.map_or("any", |b| b.as_str())
        );
        for step in &row.chain {
            if let ChainStep::Renderer {
                id,
                requires_import,
                ..
            } = step
            {
                let imported = kinds.get(id.as_str()).map(|k| k.0) == Some(RendererKind::Imported);
                if imported != *requires_import {
                    out.push(problem(
                        "selection.toml",
                        &item,
                        format!("{id}: requires_import is set exactly for imported renderers"),
                    ));
                }
            }
        }
    }
}

fn signature_problems(c: &Catalog, out: &mut Vec<CatalogProblem>) {
    let launchers: BTreeSet<&str> = c
        .launchers
        .launchers
        .iter()
        .map(|l| l.id.as_str())
        .collect();
    let renderers: BTreeSet<&str> = c
        .renderers
        .renderers
        .iter()
        .map(|r| r.id.as_str())
        .collect();
    for s in &c.signatures.signatures {
        match &s.launcher {
            Some(l) if !launchers.contains(l.as_str()) => out.push(problem(
                "signatures.toml",
                &s.id,
                format!("launcher {l} is not a launchers.toml id"),
            )),
            Some(_) if s.class != SignatureClass::Launcher => out.push(problem(
                "signatures.toml",
                &s.id,
                "only launcher signatures name a launcher",
            )),
            _ => {}
        }
        for r in &s.renderers {
            if !renderers.contains(r.as_str()) {
                out.push(problem(
                    "signatures.toml",
                    &s.id,
                    format!("unknown renderer {r}"),
                ));
            }
        }
    }
}

fn steam_problems(c: &Catalog, manifests: &BTreeMap<u32, String>, out: &mut Vec<CatalogProblem>) {
    let s = &c.steam;
    for (what, id) in [
        ("setup", &s.components.setup),
        ("depotdownloader", &s.components.depotdownloader),
    ] {
        if let Some(a) = c.components.components.iter().find(|a| &a.id == id)
            && a.entry.is_none()
        {
            out.push(problem("steam.toml", what, format!("{id} needs an entry")));
        }
    }
    if s.client.cef_flags.iter().any(|f| !f.starts_with('-')) {
        out.push(problem(
            "steam.toml",
            "client",
            "every cef_flags entry is a -flag",
        ));
    }
    for b in &s.builds {
        let item = format!("client_build {}", b.build);
        let expected = format!("{STEAM_CLIENT_DIR}/{}/", b.build);
        if !b.manifest.as_str().starts_with(&expected) {
            out.push(problem(
                "steam.toml",
                &item,
                format!("manifest {} is not under {expected}", b.manifest),
            ));
        }
        match manifests.get(&b.build) {
            None => out.push(problem(
                "steam.toml",
                &item,
                format!("manifest {} is not in the catalog", b.manifest),
            )),
            Some(text) => {
                for p in manifest_problems(b.build, text) {
                    out.push(problem("steam.toml", &item, format!("{}: {p}", b.manifest)));
                }
            }
        }
    }
}

/// `YYYY-MM-DD` with a plausible month and day.
fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let part = &s[r];
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())
            .flatten()
    };
    matches!((num(0..4), num(5..7), num(8..10)), (Some(_), Some(m), Some(d)) if (1..=12).contains(&m) && (1..=31).contains(&d))
}

// ---------------------------------------------------------------------------------------------
// Valve's client manifest (text VDF):
//   "win64" { "version" "<build>" "ostype" "…" "<package>" { "file" "…" "sha2" "<64 hex>" … } … }
//   "kvsign2" { … } "kvsignatures" { "win64" "<signature>" }
// A package may also hold per-realm blocks (`steam_win64` → `steamrow`, `steamchina`). Only what
// the pin relies on is checked; the client verifies the signature itself.

#[derive(Debug, PartialEq, Eq)]
enum Vdf<'a> {
    Str(&'a str),
    Block(Vec<(&'a str, Vdf<'a>)>),
}

impl<'a> Vdf<'a> {
    fn get(&self, key: &str) -> Option<&Vdf<'a>> {
        match self {
            Vdf::Block(entries) => entries.iter().find(|(k, _)| *k == key).map(|(_, v)| v),
            Vdf::Str(_) => None,
        }
    }

    fn str(&self) -> Option<&'a str> {
        match self {
            Vdf::Str(s) => Some(s),
            Vdf::Block(_) => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Token<'a> {
    Str(&'a str),
    Open,
    Close,
}

fn tokens(text: &str) -> Result<Vec<Token<'_>>, String> {
    let mut out = Vec::new();
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'{' => {
                out.push(Token::Open);
                i += 1;
            }
            b'}' => {
                out.push(Token::Close);
                i += 1;
            }
            b'"' => {
                let start = i + 1;
                let mut j = start;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                if j >= b.len() {
                    return Err("unterminated string".into());
                }
                out.push(Token::Str(&text[start..j]));
                i = j + 1;
            }
            c if c.is_ascii_whitespace() => i += 1,
            c => return Err(format!("unexpected byte {:?} at offset {i}", c as char)),
        }
    }
    Ok(out)
}

/// Parses `key value` / `key { … }` pairs until a `}` (inside a block) or the end (at the top).
fn entries<'a>(
    toks: &[Token<'a>],
    pos: &mut usize,
    nested: bool,
) -> Result<Vec<(&'a str, Vdf<'a>)>, String> {
    let mut out = Vec::new();
    loop {
        match (toks.get(*pos), toks.get(*pos + 1)) {
            (None, _) if !nested => return Ok(out),
            (None, _) => return Err("a block is not closed".into()),
            (Some(Token::Close), _) if nested => {
                *pos += 1;
                return Ok(out);
            }
            (Some(Token::Str(k)), Some(Token::Str(v))) => {
                out.push((*k, Vdf::Str(v)));
                *pos += 2;
            }
            (Some(Token::Str(k)), Some(Token::Open)) => {
                *pos += 2;
                let inner = entries(toks, pos, true)?;
                out.push((*k, Vdf::Block(inner)));
            }
            _ => return Err(format!("unexpected token at {}", *pos)),
        }
    }
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// What is wrong with a client manifest for `build` (empty = fine): it must be Valve's signed
/// text VDF whose `"win64"` block has `"version" "<build>"` and packages with a `sha2`.
pub fn manifest_problems(build: u32, text: &str) -> Vec<String> {
    let root = match tokens(text).and_then(|t| entries(&t, &mut 0, false)) {
        Ok(e) => Vdf::Block(e),
        Err(e) => return vec![format!("not a text VDF: {e}")],
    };
    let mut out = Vec::new();
    let Some(Vdf::Block(win64)) = root.get("win64") else {
        return vec!["has no \"win64\" block".into()];
    };
    match root
        .get("win64")
        .and_then(|w| w.get("version"))
        .and_then(Vdf::str)
    {
        Some(v) if v == build.to_string() => {}
        Some(v) => out.push(format!("version is {v}, steam.toml says {build}")),
        None => out.push("no \"version\" in \"win64\"".into()),
    }
    let mut packages = 0usize;
    for (name, value) in win64 {
        let Vdf::Block(fields) = value else { continue };
        let direct = value
            .get("sha2")
            .and_then(Vdf::str)
            .is_some_and(is_sha256_hex);
        let realms = fields
            .iter()
            .any(|(_, v)| v.get("sha2").and_then(Vdf::str).is_some_and(is_sha256_hex));
        if direct || realms {
            packages += 1;
        } else {
            out.push(format!("package {name} has no sha2"));
        }
    }
    if packages == 0 {
        out.push("lists no packages".into());
    }
    if root
        .get("kvsignatures")
        .and_then(|s| s.get("win64"))
        .is_none()
    {
        out.push("Valve's \"kvsignatures\" block is missing (edited or truncated?)".into());
    }
    out
}
