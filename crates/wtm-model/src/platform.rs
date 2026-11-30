//! Platform, architecture and graphics-API vocabulary shared by games, runtimes and renderers
//! (ARCHITECTURE §4, §10, §20).

use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

/// A game build's operating system (`SourcePreference`: MacOs > Windows > Linux).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Platform {
    #[serde(rename = "macos")]
    MacOs,
    #[serde(rename = "windows")]
    Windows,
    #[serde(rename = "linux")]
    Linux,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::MacOs => "macos",
            Platform::Windows => "windows",
            Platform::Linux => "linux",
        }
    }
}

/// A CPU architecture: of a Unix binary (`unix_arch`, checked against the runtime's, §10.3) or of
/// a game build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CpuArch {
    #[serde(rename = "x86_64")]
    X86_64,
    #[serde(rename = "arm64")]
    Arm64,
    /// 32-bit x86 (game builds only).
    #[serde(rename = "x86")]
    X86,
}

impl CpuArch {
    pub fn as_str(self) -> &'static str {
        match self {
            CpuArch::X86_64 => "x86_64",
            CpuArch::Arm64 => "arm64",
            CpuArch::X86 => "x86",
        }
    }
}

/// A PE image's bitness (the Windows side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Bitness {
    X86,
    X64,
}

impl Bitness {
    pub fn as_str(self) -> &'static str {
        match self {
            Bitness::X86 => "x86",
            Bitness::X64 => "x64",
        }
    }

    /// The prefix directory Wine loads this bitness's system DLLs from (WoW64 layout).
    pub fn system_dir(self) -> &'static str {
        match self {
            Bitness::X64 => "drive_c/windows/system32",
            Bitness::X86 => "drive_c/windows/syswow64",
        }
    }
}

/// A graphics API a game uses (one row family of the selection table, §10.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum GfxApi {
    D3d12,
    D3d11,
    D3d10,
    /// Includes D3D9Ex and fixed-function.
    D3d9,
    D3d8,
    /// Direct3D 7 and older 3D.
    D3d7,
    /// 2D DirectDraw.
    Ddraw,
    #[serde(rename = "opengl")]
    OpenGl,
    Vulkan,
}

impl GfxApi {
    pub const ALL: [GfxApi; 9] = [
        GfxApi::D3d12,
        GfxApi::D3d11,
        GfxApi::D3d10,
        GfxApi::D3d9,
        GfxApi::D3d8,
        GfxApi::D3d7,
        GfxApi::Ddraw,
        GfxApi::OpenGl,
        GfxApi::Vulkan,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            GfxApi::D3d12 => "d3d12",
            GfxApi::D3d11 => "d3d11",
            GfxApi::D3d10 => "d3d10",
            GfxApi::D3d9 => "d3d9",
            GfxApi::D3d8 => "d3d8",
            GfxApi::D3d7 => "d3d7",
            GfxApi::Ddraw => "ddraw",
            GfxApi::OpenGl => "opengl",
            GfxApi::Vulkan => "vulkan",
        }
    }
}

/// A three-valued fact (`gstreamer = "unknown"` until a check measures it).
///
/// Serialised as `"yes"`, `"no"` or `"unknown"`. Deserialising also accepts a boolean, so catalog
/// data can write a measured fact as `gstreamer = true` (ARCHITECTURE §6): `true` is `Yes`,
/// `false` is `No`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Tri {
    Yes,
    No,
    #[default]
    Unknown,
}

impl Tri {
    pub fn as_str(self) -> &'static str {
        match self {
            Tri::Yes => "yes",
            Tri::No => "no",
            Tri::Unknown => "unknown",
        }
    }
}

impl From<bool> for Tri {
    fn from(b: bool) -> Tri {
        if b { Tri::Yes } else { Tri::No }
    }
}

impl<'de> Deserialize<'de> for Tri {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Tri, D::Error> {
        struct TriVisitor;
        impl serde::de::Visitor<'_> for TriVisitor {
            type Value = Tri;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(r#""yes", "no", "unknown" or a boolean"#)
            }
            fn visit_bool<E: serde::de::Error>(self, b: bool) -> Result<Tri, E> {
                Ok(Tri::from(b))
            }
            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Tri, E> {
                match s {
                    "yes" => Ok(Tri::Yes),
                    "no" => Ok(Tri::No),
                    "unknown" => Ok(Tri::Unknown),
                    _ => Err(E::unknown_variant(s, &["yes", "no", "unknown"])),
                }
            }
        }
        d.deserialize_any(TriVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_serde() {
        for api in GfxApi::ALL {
            assert_eq!(
                serde_json::to_string(&api).unwrap(),
                format!("\"{}\"", api.as_str())
            );
        }
        for p in [Platform::MacOs, Platform::Windows, Platform::Linux] {
            assert_eq!(
                serde_json::to_string(&p).unwrap(),
                format!("\"{}\"", p.as_str())
            );
        }
        for a in [CpuArch::X86_64, CpuArch::Arm64, CpuArch::X86] {
            assert_eq!(
                serde_json::to_string(&a).unwrap(),
                format!("\"{}\"", a.as_str())
            );
        }
        for b in [Bitness::X86, Bitness::X64] {
            assert_eq!(
                serde_json::to_string(&b).unwrap(),
                format!("\"{}\"", b.as_str())
            );
        }
        for t in [Tri::Yes, Tri::No, Tri::Unknown] {
            assert_eq!(
                serde_json::to_string(&t).unwrap(),
                format!("\"{}\"", t.as_str())
            );
        }
    }

    #[test]
    fn tri_accepts_strings_and_booleans() {
        #[derive(Deserialize)]
        struct Caps {
            gstreamer: Tri,
        }
        for (text, want) in [
            ("gstreamer = true", Tri::Yes),
            ("gstreamer = false", Tri::No),
            (r#"gstreamer = "yes""#, Tri::Yes),
            (r#"gstreamer = "no""#, Tri::No),
            (r#"gstreamer = "unknown""#, Tri::Unknown),
        ] {
            assert_eq!(
                toml::from_str::<Caps>(text).unwrap().gstreamer,
                want,
                "{text}"
            );
        }
        for bad in [
            r#"gstreamer = "maybe""#,
            r#"gstreamer = "Yes""#,
            "gstreamer = 1",
        ] {
            assert!(toml::from_str::<Caps>(bad).is_err(), "{bad}");
        }
        assert_eq!(serde_json::from_str::<Tri>("true").unwrap(), Tri::Yes);
        assert_eq!(serde_json::from_str::<Tri>("\"no\"").unwrap(), Tri::No);
        // Output stays the three-valued string, so a boolean in the catalog reads back as "yes".
        assert_eq!(serde_json::to_string(&Tri::from(true)).unwrap(), "\"yes\"");
    }
}
