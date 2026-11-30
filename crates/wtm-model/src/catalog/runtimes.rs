//! `catalog/runtimes.toml` (owner: Runtime team).

use super::{ArchiveSpec, ProvenanceEntry, provenance};
use crate::{
    ArtifactId, ArtifactRef, CpuArch, DrivePolicyPref, EnvQuirk, LaneCaps, LaneId, MacVersion,
    Requirement, RuntimeLayout, RuntimeSpec, Translator, VulkanHosting, WineFlavor,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The file: `schema = 1`, an optional `[defaults]` and `[[runtime]]` tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimesFile {
    pub schema: u32,
    #[serde(default)]
    pub defaults: RuntimeDefaults,
    #[serde(default, rename = "runtime")]
    pub runtimes: Vec<RuntimeEntry>,
}

/// `[defaults]`: what the catalog sets for every game.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeDefaults {
    /// `defaults.drives` (ARCHITECTURE §9.4, §23): the `Global` layer of `runtime.drives`, the
    /// one flag that flips every game prefix if Scoped breaks too many titles (R9). Absent,
    /// it is `scoped`. The Steam prefix has its own flag, `steam.toml`'s `steam_prefix.drives`.
    #[serde(default)]
    pub drives: DrivePolicyPref,
}

/// One `[[runtime]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeEntry {
    pub id: ArtifactId,
    /// What a person reads for it ("Sikarugir 11.0 engine"), as `ArtifactEntry::name`.
    #[serde(default)]
    pub name: Option<String>,
    pub version: String,
    pub lane: LaneId,
    pub flavor: WineFlavor,
    pub translator: Translator,
    pub unix_arch: CpuArch,
    pub min_macos: MacVersion,
    pub archive: ArchiveSpec,
    pub layout: RuntimeLayout,
    /// Lane quirks, `KEY = "value"` (`SikarugirAppWine11 = "1"`).
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub vulkan: VulkanHosting,
    pub caps: LaneCaps,
    #[serde(default)]
    pub requires: Vec<Requirement>,
    pub provenance: ProvenanceEntry,
    pub requires_entitlement: Option<String>,
    /// Part of "Install the game engine" (§8.3); otherwise installed on demand.
    #[serde(default)]
    pub onboarding: bool,
}

impl RuntimeEntry {
    pub fn artifact_ref(&self) -> ArtifactRef {
        ArtifactRef {
            id: self.id.clone(),
            version: self.version.clone(),
            sha256: self.archive.sha256,
        }
    }

    pub fn to_spec(&self) -> RuntimeSpec {
        RuntimeSpec {
            artifact: self.artifact_ref(),
            lane: self.lane.clone(),
            flavor: self.flavor.clone(),
            translator: self.translator.clone(),
            unix_arch: self.unix_arch,
            layout: self.layout.clone(),
            caps: self.caps.clone(),
            quirks: self
                .env
                .iter()
                .map(|(k, v)| EnvQuirk::set(k.clone(), v.clone()))
                .collect(),
            requires: self.requires.clone(),
            vulkan: self.vulkan.clone(),
            min_macos: self.min_macos,
            provenance: provenance(&self.archive, &self.provenance),
            requires_entitlement: self.requires_entitlement.clone(),
        }
    }
}
