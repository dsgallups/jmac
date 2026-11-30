//! Controlled vocabularies and reserved names (ARCHITECTURE §14, research 05 §3).

/// The known-issue flags of research 05 §3 (`needs-launcher:<launcher id>` is checked apart).
pub const ISSUE_FLAGS: &[&str] = &[
    // anti-cheat (`anticheat-kernel` blocks the game)
    "anticheat-eac",
    "anticheat-battleye",
    "anticheat-kernel",
    // launchers
    "needs-launcher-skip",
    "launcher-broken",
    // media and multiplayer (`cutscenes-mf-missing` routes per §10.3)
    "cutscenes-mf-missing",
    "online-mp-broken",
    // input and display
    "controller-unrecognized",
    "mouse-capture",
    "alt-tab-crash",
    // performance and correctness
    "shader-stutter",
    "geometry-shader-missing",
    "tessellation-missing",
    // platform (`needs-avx` presets AVX advertising)
    "needs-avx",
    "32bit-only",
    "drm-denuvo",
];

/// `needs-launcher:<name>` (§14): shows the launcher badge; the name is a
/// `catalog/launchers.toml` id.
pub const NEEDS_LAUNCHER: &str = "needs-launcher:";

/// The engine ids `wtm-pe` reports (`ApiProfile.engine`); an engine profile for any other id
/// would never match.
pub const KNOWN_ENGINES: &[&str] = &["unity", "unreal4", "unreal5", "source", "source2", "godot"];

/// `runtime.windows_version` values (Wine's `HKCU\Software\Wine` `Version`).
pub const WINDOWS_VERSIONS: &[&str] = &[
    "winxp", "winxp64", "win7", "win8", "win81", "win10", "win11",
];

/// The allowlisted winetricks verbs (§14 "winetricks", sorted): `catalog/winetricks.toml`'s
/// verbs, each with its payloads pinned in `catalog/components.toml` (`crate::winetricks`; a lint
/// of the whole root keeps the two lists equal). A recipe may name only these, and a hand-written
/// one only those the catalog marks `macos_tested` (WP-4.3).
pub const WINETRICKS_VERBS: &[&str] = &[
    "d3dcompiler_47",
    "openal",
    "physx",
    "vcrun2005",
    "vcrun2008",
    "vcrun2010",
    "vcrun2012",
    "vcrun2013",
];

/// Launch arguments no recipe may pass. `-cef-enable-debugging` opens an unauthenticated
/// DevTools port on a logged-in Steam client (CLAUDE.md hard rule 1, §12.2).
pub const FORBIDDEN_ARGS: &[&str] = &["-cef-enable-debugging"];

/// The Wine side of every DLL override the planner locks (§11.3: `winedbg.exe=d` turns crashes
/// into exits, `winemenubuilder.exe=d` keeps Wine out of the Mac's menus).
pub const LOCKED_DLLS: &[&str] = &["winedbg.exe", "winemenubuilder.exe"];

/// Why `key` may not be set or unset in `[env]`, with what to use instead; `None` = allowed.
pub fn env_reserved(key: &str) -> Option<&'static str> {
    Some(match key {
        "WINEPREFIX" | "WINESERVER" | "WINEMSYNC" => {
            "fixed per prefix (PrefixEnv): a client that differs from its wineserver exits"
        }
        "WINEESYNC" => "esync exists on no lane; D3DMetal's hint is graphics.d3dmetal.esync_hint",
        "WINEDLLOVERRIDES" => "use [dll_overrides]",
        "WINEDLLPATH" => "set by the renderer's install strategy",
        "WINEDEBUG" => "set by the planner (probation and diagnostics modes)",
        "PATH" | "HOME" | "USER" | "LOGNAME" | "TMPDIR" | "LANG" => {
            "comes from the user session and the runtime"
        }
        "VK_DRIVER_FILES" | "VK_ICD_FILENAMES" => {
            "set by the planner from the Vulkan driver (use graphics.vulkan_driver)"
        }
        "GST_REGISTRY" => "set by the runtime",
        "SteamAppId" | "SteamGameId" => "set for Steam titles by the planner",
        "WINE_D3D_CONFIG" => "set by the wined3d renderers (use a graphics chain)",
        "DXMT_CONFIG" => "use graphics.dxmt_conf",
        "D3DM_SUPPORT_DXR" => "use graphics.dxr",
        "D3DM_MTL4" => "use graphics.d3dmetal.mtl4",
        "WINE_CPU_TOPOLOGY" => "use runtime.cpu_topology",
        "WINE_LARGE_ADDRESS_AWARE" => "use runtime.large_address_aware",
        "ROSETTA_ADVERTISE_AVX" => "use runtime.advertise_avx",
        "MTL_HUD_ENABLED" | "MTL_HUD_LOG_ENABLED" => "use graphics.hud",
        "DXMT_METALFX_SPATIAL_SWAPCHAIN" | "D3DM_ENABLE_METALFX" => "use graphics.metalfx_spatial",
        k if k.starts_with("DYLD_") => {
            "SIP strips DYLD_* through shells, and the runtime provider owns the library path"
        }
        k if k.starts_with("WINEDLLPATH_") => "set by the renderer's install strategy",
        _ => return None,
    })
}

/// Whether `flag` is in the vocabulary (`needs-launcher:<name>` with any kebab name).
pub fn is_issue_flag(flag: &str) -> bool {
    if let Some(name) = flag.strip_prefix(NEEDS_LAUNCHER) {
        return is_kebab(name);
    }
    ISSUE_FLAGS.contains(&flag)
}

/// Lowercase ASCII letters and digits in `-`-separated words.
pub fn is_kebab(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--")
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// A POSIX environment variable name.
pub fn is_env_key(s: &str) -> bool {
    let mut b = s.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_alphabetic() || c == b'_')
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary() {
        assert!(is_issue_flag("anticheat-kernel"));
        assert!(is_issue_flag("needs-launcher:ea-app"));
        assert!(!is_issue_flag("needs-launcher:"));
        assert!(!is_issue_flag("needs-launcher:EA"));
        assert!(!is_issue_flag("works-great"));
        assert!(env_reserved("DYLD_FALLBACK_LIBRARY_PATH").is_some());
        assert!(env_reserved("WINEDLLPATH_DXMT").is_some());
        assert!(env_reserved("WINEESYNC").unwrap().contains("esync_hint"));
        assert!(env_reserved("DXVK_HUD").is_none());
        assert!(is_env_key("DXVK_ASYNC") && is_env_key("_X1"));
        assert!(!is_env_key("1X") && !is_env_key("A-B") && !is_env_key(""));
        assert!(is_kebab("fallout-shelter") && !is_kebab("Fallout") && !is_kebab("a--b"));
    }
}
