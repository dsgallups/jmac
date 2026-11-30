//! Catalog file types (ARCHITECTURE §6). One submodule per `catalog/*.toml` file, each with
//! `deny_unknown_fields`, so a typo in the catalog fails `wtm-catalog`'s `build.rs`.
//!
//! The file types mirror the TOML; the domain types (`RuntimeSpec`, `RendererSpec`, …) are built
//! from them by the pure conversions here, and [`Catalog::validate`] checks the cross-file rules
//! (resolvable `requires`, selection ids that exist, no `redistributable = true` without published
//! source, …). Parsing the TOML text is `wtm-catalog`'s job; this crate does no I/O.
//!
//! Every file starts with `schema = 1` ([`SCHEMA`]).

mod components;
mod launchers;
mod macos;
mod redists;
mod renderers;
mod runtimes;
mod selection;
mod signatures;
mod steam;
mod testgames;
mod winetricks;

pub use components::*;
pub use launchers::*;
pub use macos::*;
pub use redists::*;
pub use renderers::*;
pub use runtimes::*;
pub use selection::*;
pub use signatures::*;
pub use steam::*;
pub use testgames::*;
pub use winetricks::*;

use crate::{
    ArtifactId, ArtifactKind, ArtifactRef, CatalogRev, CatalogView, CpuArch, Digest, DllLinkSpec,
    InstallStrategy, LinkConfigSpec, PREFIX_LOCKED_KEYS, Provenance, RelPath, RendererKind,
    RendererSpec, SourceStatus, Tier, Verification,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The catalog schema every file declares (`schema = 1`).
pub const SCHEMA: u32 = 1;

/// A downloadable archive, pinned by size and sha256 (§8.1 steps 2–4).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveSpec {
    pub format: ArchiveFormat,
    pub size: u64,
    /// The extracted size, for the space preflight and the 1.5× expansion cap.
    pub unpacked_size: Option<u64>,
    pub sha256: Digest,
    /// Upstream first, then mirrors.
    pub urls: Vec<String>,
    pub verification: Verification,
    /// Required with `verification = "tofu"`: when the digest was first recorded (`YYYY-MM-DD`).
    pub first_seen: Option<String>,
}

/// Archive formats `wtm-fetch` extracts (`file` = a single file, used as is).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArchiveFormat {
    #[serde(rename = "tar.xz")]
    TarXz,
    #[serde(rename = "tar.gz")]
    TarGz,
    #[serde(rename = "tar.zst")]
    TarZst,
    #[serde(rename = "tar")]
    Tar,
    #[serde(rename = "zip")]
    Zip,
    #[serde(rename = "file")]
    File,
}

/// The licence half of an artifact's provenance (the URLs and digest come from its archive).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvenanceEntry {
    pub licence: String,
    pub redistributable: bool,
    pub source: SourceStatus,
    /// Fetched on the user's machine on opt-in only, never bundled or exported (experimental
    /// renderers, §10.2).
    #[serde(default)]
    pub user_fetched: bool,
}

/// A downloadable artifact that is not a runtime (renderer archives, components, test games).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactEntry {
    pub id: ArtifactId,
    /// What a person reads for it (`DXMT 0.80`, "Valve's Steam installer"): the app's job rows and
    /// notifications (contract-changes "M4.5: polish" item 1). Absent, the id's name stands in.
    #[serde(default)]
    pub name: Option<String>,
    pub version: String,
    pub archive: ArchiveSpec,
    pub provenance: ProvenanceEntry,
    /// The architecture of any Unix binaries inside (KosmicKrisp: arm64).
    pub unix_arch: Option<CpuArch>,
    /// Part of "Install the game engine" (§8.3).
    #[serde(default)]
    pub onboarding: bool,
    /// The file to run, for components (`DepotDownloader`, `SteamSetup.exe`).
    pub entry: Option<RelPath>,
    /// An input of a build step (the compat side-car dumps `cargo xtask` reads, M4 contracts
    /// A13), never installed on a Mac: `wtm-fetch`'s `InstallSpec::all` skips it.
    #[serde(default)]
    pub build_input: bool,
}

impl ArtifactEntry {
    pub fn artifact_ref(&self) -> ArtifactRef {
        ArtifactRef {
            id: self.id.clone(),
            version: self.version.clone(),
            sha256: self.archive.sha256,
        }
    }

    pub fn provenance(&self) -> Provenance {
        provenance(&self.archive, &self.provenance)
    }
}

pub(crate) fn provenance(archive: &ArchiveSpec, p: &ProvenanceEntry) -> Provenance {
    Provenance {
        urls: archive.urls.clone(),
        verification: archive.verification,
        first_seen: archive.first_seen.clone(),
        licence: p.licence.clone(),
        source: p.source.clone(),
        redistributable: p.redistributable,
    }
}

/// The whole catalog, as compiled into the binaries (v1) or fetched signed (M6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub rev: CatalogRev,
    pub runtimes: RuntimesFile,
    pub renderers: RenderersFile,
    pub selection: SelectionFile,
    pub signatures: SignaturesFile,
    pub steam: SteamFile,
    pub components: ComponentsFile,
    pub testgames: TestgamesFile,
    pub macos: MacosFile,
    pub launchers: LaunchersFile,
    pub redists: RedistsFile,
    /// `winetricks.toml` (M4 contracts A13).
    pub winetricks: WinetricksFile,
}

/// A catalog as the `CatalogSource` seam delivers it: the TOML texts by file name, with an
/// optional minisign signature (M6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogBlob {
    pub rev: CatalogRev,
    /// `runtimes.toml` → its text, for every name in [`Catalog::FILES`].
    pub files: BTreeMap<String, String>,
    pub signature: Option<String>,
}

/// One validation finding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CatalogProblem {
    pub file: &'static str,
    pub item: String,
    pub problem: String,
}

impl fmt::Display for CatalogProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}: {}", self.file, self.item, self.problem)
    }
}

impl std::error::Error for CatalogProblem {}

/// What is wrong with a link's config file (`DllLinkSpec::config`): its section and keys become
/// INI lines in the prefix (`PrefixOp::Seed`), so each is one plain line, and the file is not the
/// DLL itself.
fn link_config_problems(l: &DllLinkSpec, c: &LinkConfigSpec) -> Vec<String> {
    let mut out = Vec::new();
    let line_break = |v: &str| v.contains(['\r', '\n', '\0']);
    let name = |v: &str| {
        !v.is_empty()
            && v.trim() == v
            && !line_break(v)
            && !v.contains(['=', '[', ']'])
            && !v.starts_with([';', '#'])
    };
    let link = format!("link {} ({})", l.name, l.arch.as_str());
    if c.file == l.file {
        out.push(format!("{link}: its config file is the DLL"));
    }
    if !name(&c.section) {
        out.push(format!(
            "{link}: config section {:?} is not a plain name",
            c.section
        ));
    }
    if c.set.is_empty() {
        out.push(format!("{link}: config sets no key"));
    }
    for (k, v) in &c.set {
        if !name(k) {
            out.push(format!("{link}: config key {k:?} is not a plain name"));
        }
        if line_break(v) || v.trim() != v {
            out.push(format!(
                "{link}: config value {v:?} of {k} is not one trimmed line"
            ));
        }
    }
    out
}

struct Problems(Vec<CatalogProblem>);

impl Problems {
    fn push(&mut self, file: &'static str, item: impl fmt::Display, problem: impl Into<String>) {
        self.0.push(CatalogProblem {
            file,
            item: item.to_string(),
            problem: problem.into(),
        });
    }
}

impl Catalog {
    /// The catalog files, in the order `wtm-catalog` loads them.
    pub const FILES: [&'static str; 11] = [
        "runtimes.toml",
        "renderers.toml",
        "selection.toml",
        "signatures.toml",
        "steam.toml",
        "components.toml",
        "testgames.toml",
        "macos.toml",
        "launchers.toml",
        "redists.toml",
        "winetricks.toml",
    ];

    /// Every downloadable artifact as `(file, id, archive, provenance)`.
    fn archives(&self) -> Vec<(&'static str, ArtifactRef, &ArchiveSpec, &ProvenanceEntry)> {
        let mut out = Vec::new();
        for r in &self.runtimes.runtimes {
            out.push(("runtimes.toml", r.artifact_ref(), &r.archive, &r.provenance));
        }
        for (file, list) in [
            ("renderers.toml", &self.renderers.artifacts),
            ("components.toml", &self.components.components),
            ("testgames.toml", &self.testgames.artifacts),
        ] {
            for a in list {
                out.push((file, a.artifact_ref(), &a.archive, &a.provenance));
            }
        }
        out
    }

    /// The catalog's display name of any artifact (`name`), if it gives one.
    pub fn artifact_name(&self, id: &ArtifactId) -> Option<&str> {
        let runtimes = self
            .runtimes
            .runtimes
            .iter()
            .map(|r| (&r.id, r.name.as_deref()));
        let others = self
            .renderers
            .artifacts
            .iter()
            .chain(&self.components.components)
            .chain(&self.testgames.artifacts)
            .map(|a| (&a.id, a.name.as_deref()));
        runtimes
            .chain(others)
            .find(|(a, _)| *a == id)
            .and_then(|(_, n)| n)
            .filter(|n| !n.trim().is_empty())
    }

    /// The pinned reference of any catalog artifact.
    pub fn artifact_ref(&self, id: &ArtifactId) -> Option<ArtifactRef> {
        self.archives()
            .into_iter()
            .find(|(_, r, _, _)| &r.id == id)
            .map(|(_, r, _, _)| r)
    }

    /// The provenance of any catalog artifact.
    pub fn provenance(&self, id: &ArtifactId) -> Option<Provenance> {
        self.archives()
            .into_iter()
            .find(|(_, r, _, _)| &r.id == id)
            .map(|(_, _, a, p)| provenance(a, p))
    }

    /// The artifacts of "Install the game engine" (§8.3).
    pub fn onboarding_set(&self) -> Vec<ArtifactId> {
        let runtimes = self
            .runtimes
            .runtimes
            .iter()
            .filter(|r| r.onboarding)
            .map(|r| r.id.clone());
        let others = self
            .renderers
            .artifacts
            .iter()
            .chain(&self.components.components)
            .filter(|a| a.onboarding)
            .map(|a| a.id.clone());
        runtimes.chain(others).collect()
    }

    pub fn runtime_specs(&self) -> Vec<crate::RuntimeSpec> {
        self.runtimes
            .runtimes
            .iter()
            .map(RuntimeEntry::to_spec)
            .collect()
    }

    /// Every renderer with its artifact resolved. Fails on the first renderer whose artifact is
    /// not in `renderers.toml` (which [`Catalog::validate`] also reports).
    pub fn renderer_specs(&self) -> Result<Vec<RendererSpec>, CatalogProblem> {
        self.renderers
            .renderers
            .iter()
            .map(|r| {
                let artifact = match &r.artifact {
                    None => None,
                    Some(id) => Some(
                        self.renderers
                            .artifacts
                            .iter()
                            .find(|a| &a.id == id)
                            .map(ArtifactEntry::artifact_ref)
                            .ok_or_else(|| CatalogProblem {
                                file: "renderers.toml",
                                item: r.id.to_string(),
                                problem: format!("artifact {id} is not declared"),
                            })?,
                    ),
                };
                Ok(r.to_spec(artifact))
            })
            .collect()
    }

    /// The planner's view of this catalog.
    pub fn view(&self) -> Result<CatalogView, CatalogProblem> {
        Ok(CatalogView {
            rev: self.rev.clone(),
            runtimes: self.runtime_specs(),
            renderers: self.renderer_specs()?,
            selection: self.selection.clone(),
            macos: self.macos.clone(),
        })
    }

    /// Checks every cross-file rule. An empty result means the catalog is valid.
    pub fn validate(&self) -> Vec<CatalogProblem> {
        let mut p = Problems(Vec::new());
        self.validate_schemas(&mut p);
        let artifacts = self.validate_artifacts(&mut p);
        self.validate_runtimes(&mut p);
        let renderers = self.validate_renderers(&mut p);
        self.validate_selection(&mut p, &renderers);
        self.validate_signatures(&mut p);
        self.validate_steam(&mut p);
        for e in &self.macos.entries {
            if !artifacts.contains_key(&e.artifact) {
                p.push("macos.toml", &e.artifact, "unknown artifact");
            }
        }
        for g in &self.testgames.games {
            for a in &g.artifacts {
                if !self.testgames.artifacts.iter().any(|t| &t.id == a) {
                    p.push(
                        "testgames.toml",
                        &g.id,
                        format!("artifact {a} is not declared in this file"),
                    );
                }
            }
        }
        unique(
            &mut p,
            "launchers.toml",
            self.launchers.launchers.iter().map(|l| l.id.as_str()),
        );
        unique(
            &mut p,
            "redists.toml",
            self.redists.redists.iter().map(|r| r.id.as_str()),
        );
        self.validate_winetricks(&mut p);
        p.0
    }

    fn validate_schemas(&self, p: &mut Problems) {
        for (file, schema) in [
            ("runtimes.toml", self.runtimes.schema),
            ("renderers.toml", self.renderers.schema),
            ("selection.toml", self.selection.schema),
            ("signatures.toml", self.signatures.schema),
            ("steam.toml", self.steam.schema),
            ("components.toml", self.components.schema),
            ("testgames.toml", self.testgames.schema),
            ("macos.toml", self.macos.schema),
            ("launchers.toml", self.launchers.schema),
            ("redists.toml", self.redists.schema),
            ("winetricks.toml", self.winetricks.schema),
        ] {
            if schema != SCHEMA {
                p.push(
                    file,
                    "schema",
                    format!("is {schema}, this build reads {SCHEMA}"),
                );
            }
        }
    }

    /// Returns every artifact id with its kind.
    fn validate_artifacts(&self, p: &mut Problems) -> BTreeMap<ArtifactId, ArtifactKind> {
        let mut seen = BTreeMap::new();
        for (file, r, archive, prov) in self.archives() {
            let expected = match file {
                "runtimes.toml" => ArtifactKind::Runtime,
                "renderers.toml" => ArtifactKind::Renderer,
                _ => ArtifactKind::Component,
            };
            if r.id.kind() != expected {
                p.push(
                    file,
                    &r.id,
                    format!("must be a {}/ artifact", expected.as_str()),
                );
            }
            if seen.insert(r.id.clone(), r.id.kind()).is_some() {
                p.push(file, &r.id, "duplicate artifact id");
            }
            // What the app shows for it (contract-changes "M4.5: polish" item 1): plain words, so
            // no id (a slash) and no Wine vocabulary (ARCHITECTURE §16.1). `wtm-catalog`'s tests
            // check that the compiled catalog names every artifact.
            if let Some(n) = self.artifact_name(&r.id)
                && (n.contains('/') || n.to_ascii_lowercase().contains("wine"))
            {
                p.push(file, &r.id, format!("name {n:?} is not plain words"));
            }
            if archive.urls.is_empty() {
                p.push(file, &r.id, "no URLs");
            }
            for u in &archive.urls {
                if !u.starts_with("https://") {
                    p.push(file, &r.id, format!("URL is not https: {u}"));
                }
            }
            if archive.size == 0 {
                p.push(file, &r.id, "size is 0");
            }
            match archive.verification {
                Verification::Tofu if archive.first_seen.is_none() => {
                    p.push(file, &r.id, "tofu verification needs first_seen");
                }
                Verification::CodesignAnchorApple => {
                    p.push(
                        file,
                        &r.id,
                        "codesign-anchor-apple is for user imports, not catalog artifacts",
                    );
                }
                _ => {}
            }
            if prov.redistributable && !matches!(prov.source, SourceStatus::Published { .. }) {
                p.push(file, &r.id, "redistributable = true needs published source");
            }
            if prov.user_fetched && prov.redistributable {
                p.push(
                    file,
                    &r.id,
                    "user_fetched artifacts are never redistributable",
                );
            }
            if prov.licence.trim().is_empty() {
                p.push(file, &r.id, "empty licence");
            }
        }
        for (file, list) in [
            ("renderers.toml", &self.renderers.artifacts),
            ("components.toml", &self.components.components),
            ("testgames.toml", &self.testgames.artifacts),
        ] {
            for a in list.iter().filter(|a| a.build_input && a.onboarding) {
                p.push(
                    file,
                    &a.id,
                    "a build input is never installed, so it cannot be part of onboarding",
                );
            }
        }
        seen
    }

    /// `winetricks.toml`: unique verbs whose payloads are single-file `components.toml`
    /// artifacts, and redists that name a listed verb.
    fn validate_winetricks(&self, p: &mut Problems) {
        unique(
            p,
            "winetricks.toml",
            self.winetricks.verbs.iter().map(|v| v.verb.as_str()),
        );
        for v in &self.winetricks.verbs {
            if v.verb.is_empty()
                || !v
                    .verb
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                p.push("winetricks.toml", &v.verb, "a verb is [A-Za-z0-9_-]+");
            }
            for id in &v.payloads {
                match self.components.components.iter().find(|a| &a.id == id) {
                    None => p.push(
                        "winetricks.toml",
                        &v.verb,
                        format!("payload {id} is not a components.toml artifact"),
                    ),
                    Some(a) if a.archive.format != ArchiveFormat::File => p.push(
                        "winetricks.toml",
                        &v.verb,
                        format!("payload {id} is not format = \"file\""),
                    ),
                    Some(_) => {}
                }
            }
        }
        for r in &self.redists.redists {
            if let Some(verb) = &r.winetricks
                && self.winetricks.verb(verb).is_none()
            {
                p.push(
                    "redists.toml",
                    &r.id,
                    format!("winetricks verb {verb} is not in winetricks.toml"),
                );
            }
        }
    }

    fn validate_runtimes(&self, p: &mut Problems) {
        for r in &self.runtimes.runtimes {
            for req in &r.requires {
                match self.runtimes.runtimes.iter().find(|o| o.id == req.artifact) {
                    None => p.push(
                        "runtimes.toml",
                        &r.id,
                        format!("requires {}, which is not a catalog runtime", req.artifact),
                    ),
                    Some(o) if o.id == r.id => p.push("runtimes.toml", &r.id, "requires itself"),
                    Some(_) => {}
                }
                if req.must_reach.is_empty() {
                    p.push(
                        "runtimes.toml",
                        &r.id,
                        format!("requirement {} has no must_reach", req.env),
                    );
                }
                let mut dirs = BTreeSet::new();
                for sub in std::iter::once(&req.subpath).chain(&req.extra_subpaths) {
                    if !dirs.insert(sub.as_str()) {
                        p.push(
                            "runtimes.toml",
                            &r.id,
                            format!("requirement {} lists {sub} twice", req.env),
                        );
                    }
                }
                if PREFIX_LOCKED_KEYS.contains(&req.env.as_str()) {
                    p.push(
                        "runtimes.toml",
                        &r.id,
                        format!("requirement env {} is fixed by the prefix", req.env),
                    );
                }
            }
            if !r.caps.self_contained && r.requires.is_empty() {
                p.push(
                    "runtimes.toml",
                    &r.id,
                    "not self_contained but declares no requirement",
                );
            }
            for key in r.env.keys() {
                if key.is_empty() || key.contains('=') {
                    p.push("runtimes.toml", &r.id, format!("bad env key {key:?}"));
                }
                if PREFIX_LOCKED_KEYS.contains(&key.as_str()) {
                    // `PrefixEnv::new` refuses it too: the prefix alone sets these (msync).
                    p.push(
                        "runtimes.toml",
                        &r.id,
                        format!("env {key} is fixed by the prefix, not the lane"),
                    );
                }
            }
        }
    }

    /// Returns renderer ids with kind and tier.
    fn validate_renderers(&self, p: &mut Problems) -> BTreeMap<String, (RendererKind, Tier)> {
        let mut ids = BTreeMap::new();
        let sigs: BTreeSet<&str> = self
            .signatures
            .signatures
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        for r in &self.renderers.renderers {
            if ids.insert(r.id.to_string(), (r.kind, r.tier)).is_some() {
                p.push("renderers.toml", &r.id, "duplicate renderer id");
            }
            let artifact = r
                .artifact
                .as_ref()
                .and_then(|id| self.renderers.artifacts.iter().find(|a| &a.id == id));
            match (&r.artifact, artifact) {
                (Some(id), None) => {
                    p.push(
                        "renderers.toml",
                        &r.id,
                        format!("artifact {id} is not declared"),
                    );
                }
                (None, _) if !matches!(r.kind, RendererKind::Builtin | RendererKind::Imported) => {
                    p.push(
                        "renderers.toml",
                        &r.id,
                        "only builtin and imported renderers have no artifact",
                    );
                }
                _ => {}
            }
            // Hard rule 2: D3DMetal is never downloaded; the user imports GPTK, so an imported
            // renderer names no catalog artifact at all (not only no `codesign-anchor-apple` one).
            if (r.kind == RendererKind::Imported || r.tier == Tier::UserImported)
                && r.artifact.is_some()
            {
                p.push(
                    "renderers.toml",
                    &r.id,
                    "imported renderers are never downloaded and name no artifact",
                );
            }
            for e in &r.env {
                if PREFIX_LOCKED_KEYS.contains(&e.key.as_str()) {
                    p.push(
                        "renderers.toml",
                        &r.id,
                        format!("env {} is fixed by the prefix", e.key),
                    );
                }
            }
            if r.tier == Tier::Experimental && artifact.is_some_and(|a| !a.provenance.user_fetched)
            {
                p.push(
                    "renderers.toml",
                    &r.id,
                    "experimental renderers must be user_fetched",
                );
            }
            if r.kind == RendererKind::VulkanDriver {
                if r.icd.is_none() {
                    p.push("renderers.toml", &r.id, "a vulkan-driver needs icd");
                }
            } else if r.strategies.is_empty() {
                p.push("renderers.toml", &r.id, "no install strategy");
            }
            if r.apis.is_empty() && r.kind != RendererKind::VulkanDriver {
                p.push("renderers.toml", &r.id, "no apis");
            }
            for s in &r.signatures {
                if !sigs.contains(s.as_str()) {
                    p.push("renderers.toml", &r.id, format!("unknown signature {s}"));
                }
            }
            for rule in &r.strategies {
                let InstallStrategy::PrefixLink { links, .. } = &rule.strategy else {
                    continue;
                };
                for l in links {
                    if let Some(c) = &l.config {
                        for problem in link_config_problems(l, c) {
                            p.push("renderers.toml", &r.id, problem);
                        }
                    }
                }
            }
        }
        for r in &self.renderers.renderers {
            for d in r.vulkan_driver.iter().flat_map(|v| &v.candidates) {
                match ids.get(d.as_str()) {
                    Some((RendererKind::VulkanDriver, _)) => {}
                    Some(_) => p.push(
                        "renderers.toml",
                        &r.id,
                        format!("{d} is not a vulkan-driver"),
                    ),
                    None => p.push(
                        "renderers.toml",
                        &r.id,
                        format!("unknown vulkan driver {d}"),
                    ),
                }
            }
        }
        ids
    }

    fn validate_selection(
        &self,
        p: &mut Problems,
        renderers: &BTreeMap<String, (RendererKind, Tier)>,
    ) {
        let mut rows = BTreeSet::new();
        for row in &self.selection.rows {
            let item = format!(
                "{}/{}",
                row.api.as_str(),
                row.bitness.map_or("any", |b| b.as_str())
            );
            if !rows.insert((row.api, row.bitness)) {
                p.push("selection.toml", &item, "duplicate row");
            }
            if row.chain.is_empty() {
                p.push("selection.toml", &item, "empty chain");
            }
            for step in &row.chain {
                match step {
                    ChainStep::Renderer {
                        id, vulkan_driver, ..
                    } => {
                        match renderers.get(id.as_str()) {
                            None => {
                                p.push("selection.toml", &item, format!("unknown renderer {id}"))
                            }
                            Some((_, Tier::Experimental)) => p.push(
                                "selection.toml",
                                &item,
                                format!("{id} is experimental and may not be in a default chain"),
                            ),
                            Some((RendererKind::VulkanDriver, _)) => p.push(
                                "selection.toml",
                                &item,
                                format!("{id} is a vulkan-driver, never a chain step"),
                            ),
                            Some(_) => {}
                        }
                        if let Some(d) = vulkan_driver
                            && renderers.get(d.as_str()).map(|x| x.0)
                                != Some(RendererKind::VulkanDriver)
                        {
                            p.push(
                                "selection.toml",
                                &item,
                                format!("{d} is not a vulkan-driver"),
                            );
                        }
                    }
                    ChainStep::Api { api } => {
                        if !self.selection.rows.iter().any(|r| r.api == *api) {
                            p.push(
                                "selection.toml",
                                &item,
                                format!("falls through to {}, which has no row", api.as_str()),
                            );
                        }
                        if *api == row.api {
                            p.push("selection.toml", &item, "falls through to itself");
                        }
                    }
                    ChainStep::EngineSwitch { .. } => {}
                }
            }
            for id in row.experimental.iter().chain(&row.never) {
                if !renderers.contains_key(id.as_str()) {
                    p.push("selection.toml", &item, format!("unknown renderer {id}"));
                }
            }
            for id in &row.experimental {
                if renderers
                    .get(id.as_str())
                    .is_some_and(|(_, t)| *t != Tier::Experimental)
                {
                    p.push(
                        "selection.toml",
                        &item,
                        format!("{id} is listed experimental but its tier is not"),
                    );
                }
            }
        }
    }

    fn validate_signatures(&self, p: &mut Problems) {
        unique(
            p,
            "signatures.toml",
            self.signatures.signatures.iter().map(|s| s.id.as_str()),
        );
        for s in &self.signatures.signatures {
            if s.contains.is_empty() || s.contains.iter().any(String::is_empty) {
                p.push(
                    "signatures.toml",
                    &s.id,
                    "needs non-empty `contains` patterns",
                );
            }
            if s.class == SignatureClass::Launcher && s.launcher.is_none() {
                p.push(
                    "signatures.toml",
                    &s.id,
                    "launcher signatures name their launcher",
                );
            }
        }
    }

    fn validate_steam(&self, p: &mut Problems) {
        let s = &self.steam;
        if s.client.policy == ClientPinPolicy::Pinned
            && !s.builds.iter().any(|b| b.build == s.client.build)
        {
            p.push(
                "steam.toml",
                "client",
                format!("pinned build {} has no [[client_build]]", s.client.build),
            );
        }
        unique(
            p,
            "steam.toml",
            s.builds.iter().map(|b| b.build.to_string()),
        );
        for (what, id) in [
            ("setup", &s.components.setup),
            ("depotdownloader", &s.components.depotdownloader),
        ] {
            // `component/` ids also name test games, so check the file, not the id kind.
            if !self.components.components.iter().any(|a| &a.id == id) {
                p.push(
                    "steam.toml",
                    what,
                    format!("{id} is not a components.toml artifact"),
                );
            }
        }
        if s.client
            .cef_flags
            .iter()
            .any(|f| f == "-cef-enable-debugging")
        {
            p.push(
                "steam.toml",
                "client",
                "-cef-enable-debugging opens an unauthenticated DevTools port (CI only)",
            );
        }
    }
}

fn unique<I, S>(p: &mut Problems, file: &'static str, ids: I)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(id.as_ref().to_owned()) {
            p.push(file, id.as_ref(), "duplicate id");
        }
    }
}
