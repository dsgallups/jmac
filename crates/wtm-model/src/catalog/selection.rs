//! `catalog/selection.toml` (owner: Graphics team): the per-API default chains of §10.2.

use crate::{Bitness, GfxApi, RendererId};
use serde::{Deserialize, Serialize};

/// The file: `schema = 1` and `[[row]]` tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionFile {
    pub schema: u32,
    #[serde(default, rename = "row")]
    pub rows: Vec<SelectionRow>,
}

impl SelectionFile {
    /// The row for `api` and `bitness`: an exact bitness match first, then a bitness-agnostic row.
    pub fn row(&self, api: GfxApi, bitness: Bitness) -> Option<&SelectionRow> {
        self.rows
            .iter()
            .find(|r| r.api == api && r.bitness == Some(bitness))
            .or_else(|| {
                self.rows
                    .iter()
                    .find(|r| r.api == api && r.bitness.is_none())
            })
    }
}

/// One row of the selection table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionRow {
    pub api: GfxApi,
    /// `None` = both bitnesses.
    pub bitness: Option<Bitness>,
    /// The stable-tier default chain, in order.
    pub chain: Vec<ChainStep>,
    /// Opt-in, user-fetched, never auto-picked.
    #[serde(default)]
    pub experimental: Vec<RendererId>,
    /// Never offered for this row.
    #[serde(default)]
    pub never: Vec<RendererId>,
    pub note: Option<String>,
}

/// One step of a default chain:
/// `{ step = "renderer", id = "dxmt-0.80" }`, `{ step = "engine-switch", to = "d3d11" }`,
/// `{ step = "api", api = "d3d11" }` (continue with that API's chain).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ChainStep {
    Renderer {
        id: RendererId,
        /// The paired Vulkan driver, for Vulkan-based renderers (`moltenvk-1.4.2`).
        #[serde(default)]
        vulkan_driver: Option<RendererId>,
        /// Only when the user has imported it (D3DMetal).
        #[serde(default)]
        requires_import: bool,
    },
    /// The engine's own switch to another API (`-dx11`, `-force-d3d11`), from the engine profile.
    EngineSwitch { to: GfxApi },
    /// Continue with another API's chain.
    Api { api: GfxApi },
}
