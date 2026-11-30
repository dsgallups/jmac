//! `catalog/renderers.toml` (owner: Graphics team): renderer archives (`[[artifact]]`) and the
//! renderers built from them (`[[renderer]]`).

use super::ArtifactEntry;
use crate::{
    ArtifactId, ArtifactRef, Bitness, CpuArch, DllOverrides, EnvQuirk, GfxApi, LaneCapsReq,
    PeFlavours, RelPath, RendererId, RendererKind, RendererSpec, SignatureId, StrategyRule, Tier,
    VulkanDriverReq,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderersFile {
    pub schema: u32,
    #[serde(default, rename = "artifact")]
    pub artifacts: Vec<ArtifactEntry>,
    #[serde(default, rename = "renderer")]
    pub renderers: Vec<RendererEntry>,
}

/// One `[[renderer]]`: a `RendererSpec` whose artifact is named by id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RendererEntry {
    pub id: RendererId,
    pub kind: RendererKind,
    /// An `[[artifact]]` of this file; absent for builtins and the D3DMetal import.
    pub artifact: Option<ArtifactId>,
    #[serde(default)]
    pub apis: BTreeSet<GfxApi>,
    #[serde(default)]
    pub bitness: BTreeSet<Bitness>,
    #[serde(default)]
    pub pe_flavours: PeFlavours,
    pub unix_arch: Option<CpuArch>,
    #[serde(default)]
    pub needs: LaneCapsReq,
    pub vulkan_driver: Option<VulkanDriverReq>,
    pub tier: Tier,
    #[serde(default)]
    pub strategies: Vec<StrategyRule>,
    #[serde(default)]
    pub env: Vec<EnvQuirk>,
    #[serde(default)]
    pub dll_overrides: DllOverrides,
    #[serde(default)]
    pub signatures: Vec<SignatureId>,
    pub icd: Option<RelPath>,
}

impl RendererEntry {
    pub fn to_spec(&self, artifact: Option<ArtifactRef>) -> RendererSpec {
        RendererSpec {
            id: self.id.clone(),
            kind: self.kind,
            artifact,
            apis: self.apis.clone(),
            bitness: self.bitness.clone(),
            pe_flavours: self.pe_flavours.clone(),
            unix_arch: self.unix_arch,
            needs: self.needs.clone(),
            vulkan_driver: self.vulkan_driver.clone(),
            tier: self.tier,
            strategies: self.strategies.clone(),
            env: self.env.clone(),
            dll_overrides: self.dll_overrides.clone(),
            signatures: self.signatures.clone(),
            icd: self.icd.clone(),
        }
    }
}
