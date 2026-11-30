//! Which graphics API a DLL name stands for (ARCHITECTURE §10.1, §10.2 rows).

use wtm_model::GfxApi;

/// The API a DLL belongs to, by its lowercased file name. `dxgi.dll` alone names no API: D3D10,
/// 11 and 12 all use it, so it only accompanies one of theirs. `ddraw.dll` is 2D DirectDraw; the
/// scan adds D3D ≤ 7 when Direct3D interface GUIDs appear beside it.
pub fn api_of_dll(name: &str) -> Option<GfxApi> {
    let n = name.strip_suffix(".dll").unwrap_or(name);
    Some(match n {
        "d3d12" | "d3d12core" => GfxApi::D3d12,
        "d3d11" | "d3d11on12" | "d3d11_1sdklayers" => GfxApi::D3d11,
        "d3d10" | "d3d10_1" | "d3d10core" | "d3d10_1core" => GfxApi::D3d10,
        "d3d9" => GfxApi::D3d9,
        "d3d8" => GfxApi::D3d8,
        "d3dim" | "d3dim700" | "d3drm" => GfxApi::D3d7,
        "ddraw" => GfxApi::Ddraw,
        "opengl32" => GfxApi::OpenGl,
        "vulkan-1" => GfxApi::Vulkan,
        // The D3DX helper libraries imply their Direct3D version (`d3dx9_43.dll`).
        _ if n.starts_with("d3dx9_") => GfxApi::D3d9,
        _ if n.starts_with("d3dx8") => GfxApi::D3d8,
        _ if n.starts_with("d3dx10") => GfxApi::D3d10,
        _ if n.starts_with("d3dx11") => GfxApi::D3d11,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dll_names_map_to_rows() {
        for (dll, api) in [
            ("d3d12.dll", Some(GfxApi::D3d12)),
            ("d3d12core.dll", Some(GfxApi::D3d12)),
            ("d3d11.dll", Some(GfxApi::D3d11)),
            ("d3d10_1.dll", Some(GfxApi::D3d10)),
            ("d3d9.dll", Some(GfxApi::D3d9)),
            ("d3dx9_43.dll", Some(GfxApi::D3d9)),
            ("d3d8.dll", Some(GfxApi::D3d8)),
            ("ddraw.dll", Some(GfxApi::Ddraw)),
            ("d3dim700.dll", Some(GfxApi::D3d7)),
            ("opengl32.dll", Some(GfxApi::OpenGl)),
            ("vulkan-1.dll", Some(GfxApi::Vulkan)),
            ("dxgi.dll", None),
            ("d3dcompiler_47.dll", None),
            ("kernel32.dll", None),
            ("dinput8.dll", None),
        ] {
            assert_eq!(api_of_dll(dll), api, "{dll}");
        }
    }
}
