//! The renderer DLLs the per-exe AppDefaults floor pins (research 09 §1 "Layer 1"; M4 WP-4.7
//! task 13): `wtm_prefix::appdefaults` keeps Steam's own executables on Wine's builtin for each of
//! them, and the Steam client's environment must name none of them (the env outranks AppDefaults;
//! `tests/steam_client_env.rs`).

use std::collections::BTreeSet;
use wtm_model::catalog::Catalog;
use wtm_model::{DllName, InstallStrategy};

/// Renderer DLLs pinned whatever the catalog says today: Direct3D 8–12, DXGI, DirectDraw and
/// OpenGL, the names a renderer replaces.
pub const KNOWN_RENDERER_DLLS: [&str; 11] = [
    "d3d8",
    "d3d9",
    "d3d10",
    "d3d10_1",
    "d3d10core",
    "d3d11",
    "d3d12",
    "d3d12core",
    "dxgi",
    "ddraw",
    "opengl32",
];

/// Every DLL a catalog renderer links into a prefix or overrides (its `dll_overrides`, its
/// `prefix-link` strategies' links and overrides), plus [`KNOWN_RENDERER_DLLS`].
pub fn renderer_dlls(c: &Catalog) -> BTreeSet<DllName> {
    let mut out: BTreeSet<DllName> = KNOWN_RENDERER_DLLS
        .iter()
        .filter_map(|n| DllName::new(*n).ok())
        .collect();
    for r in c.renderer_specs().unwrap_or_default() {
        out.extend(r.dll_overrides.0.keys().cloned());
        for rule in &r.strategies {
            if let InstallStrategy::PrefixLink { links, overrides } = &rule.strategy {
                out.extend(links.iter().map(|l| l.name.clone()));
                out.extend(overrides.0.keys().cloned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_renderers_name_their_dlls() {
        let c = wtm_catalog::compiled().unwrap().catalog().clone();
        let names: Vec<String> = renderer_dlls(&c)
            .into_iter()
            .map(|d| d.as_str().to_owned())
            .collect();
        for n in [
            "d3d9",
            "d3d11",
            "dxgi",
            "ddraw",
            "opengl32",
            "winemetalgl",
            "d3d12core",
        ] {
            assert!(names.contains(&n.to_owned()), "{n}: {names:?}");
        }
        assert!(
            !names
                .iter()
                .any(|n| n.contains("winedbg") || n.contains("mscoree"))
        );
    }
}
