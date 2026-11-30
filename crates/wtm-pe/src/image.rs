//! One PE image: machine, imports, delay imports, DLL-name strings in its data, sections and the
//! facts the scan needs (ARCHITECTURE §10.1). goblin reads the headers, sections and the import
//! table; the delay-import table, the data strings and the resources are read here on top of
//! goblin's section map.

use crate::PeError;
use goblin::options::ParseMode;
use goblin::pe::PE;
use goblin::pe::options::ParseOptions;
use goblin::pe::section_table::SectionTable;
use std::collections::BTreeSet;
use wtm_model::{Bitness, CpuArch, PeStamp};

/// `IMAGE_FILE_HEADER.Machine` values the scan names.
pub const MACHINE_I386: u16 = 0x014c;
pub const MACHINE_AMD64: u16 = 0x8664;
pub const MACHINE_ARM64: u16 = 0xaa64;
pub const MACHINE_ARMNT: u16 = 0x01c4;

/// Largest PE the scan reads into memory (a few UE shipping executables pass 500 MB).
pub const MAX_PE_BYTES: u64 = 1 << 30;

/// Most DLL names kept per image from its data strings.
const MAX_DLL_STRINGS: usize = 512;
/// Most delay-import descriptors read (a real image has a few dozen).
const MAX_DELAY_DESCRIPTORS: usize = 4096;

/// The CPU an image is built for (`IMAGE_FILE_HEADER.Machine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Machine {
    X86,
    X64,
    Arm64,
    Arm,
    Other(u16),
}

impl Machine {
    pub fn from_raw(m: u16) -> Machine {
        match m {
            MACHINE_I386 => Machine::X86,
            MACHINE_AMD64 => Machine::X64,
            MACHINE_ARM64 => Machine::Arm64,
            MACHINE_ARMNT => Machine::Arm,
            other => Machine::Other(other),
        }
    }

    /// The Windows-side bitness the x86 lanes run; `None` for ARM images (no v1 lane runs them,
    /// ARCHITECTURE §20).
    pub fn bitness(self) -> Option<Bitness> {
        match self {
            Machine::X86 => Some(Bitness::X86),
            Machine::X64 => Some(Bitness::X64),
            _ => None,
        }
    }

    /// The CPU architecture of the image (`GameBuild::arches`).
    pub fn cpu_arch(self) -> Option<CpuArch> {
        match self {
            Machine::X86 => Some(CpuArch::X86),
            Machine::X64 => Some(CpuArch::X86_64),
            Machine::Arm64 => Some(CpuArch::Arm64),
            _ => None,
        }
    }

    /// `x86` | `x64` | `arm64` | `arm` | `0x<hex>`.
    pub fn key(self) -> String {
        match self {
            Machine::X86 => "x86".into(),
            Machine::X64 => "x64".into(),
            Machine::Arm64 => "arm64".into(),
            Machine::Arm => "arm".into(),
            Machine::Other(m) => format!("{m:#06x}"),
        }
    }
}

/// What the scan learns from one PE image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeInfo {
    pub machine: Machine,
    pub is_dll: bool,
    /// `TimeDateStamp` + `SizeOfImage` (the cheap build pin, `BuildFingerprint::pe_stamp`).
    pub stamp: PeStamp,
    /// DLLs of the import table, lowercased.
    pub imports: BTreeSet<String>,
    /// DLLs of the delay-import table, lowercased (Unreal delay-loads its RHI DLLs).
    pub delay_imports: BTreeSet<String>,
    /// `*.dll` names found as ASCII or UTF-16 strings in the initialized-data sections
    /// (`LoadLibrary("vulkan-1.dll")`), lowercased; at most 512.
    pub dll_strings: BTreeSet<String>,
    /// Section names (`.text`, `.bind`, …).
    pub sections: Vec<String>,
    /// A CLR header: a .NET assembly.
    pub dotnet: bool,
    /// Direct3D ≤ 7 interface GUIDs (`IID_IDirect3D7`, …) appear in the data: ddraw is used for
    /// 3D, not only 2D DirectDraw.
    pub d3d7_iids: bool,
    /// Unreal's build branch string (`++UE4+Release-4.27`), ASCII or UTF-16, if present.
    pub unreal_branch: Option<String>,
    /// `VS_FIXEDFILEINFO` file version (major, minor, build, revision).
    pub file_version: Option<[u16; 4]>,
}

impl PeInfo {
    /// SteamStub wraps the entry point in a `.bind` section (§10.1).
    pub fn has_bind_section(&self) -> bool {
        self.sections.iter().any(|s| s == ".bind")
    }

    /// Every DLL the image names: imports, delay imports and data strings.
    pub fn all_dlls(&self) -> impl Iterator<Item = &str> {
        self.imports
            .iter()
            .chain(&self.delay_imports)
            .chain(&self.dll_strings)
            .map(String::as_str)
    }

    /// The DLLs the image links against (imports and delay imports, not strings).
    pub fn linked_dlls(&self) -> impl Iterator<Item = &str> {
        self.imports
            .iter()
            .chain(&self.delay_imports)
            .map(String::as_str)
    }
}

/// A parsed image together with its bytes, for the readers that need goblin's section map
/// (resources, icons).
pub(crate) struct Parsed<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) pe: PE<'a>,
    pub(crate) opts: ParseOptions,
}

impl<'a> Parsed<'a> {
    pub(crate) fn parse(bytes: &'a [u8]) -> Result<Parsed<'a>, PeError> {
        if bytes.len() < 0x40 || &bytes[..2] != b"MZ" {
            return Err(PeError::NotPe("no MZ header".into()));
        }
        let mut strict = ParseOptions::default();
        strict.parse_attribute_certificates = false;
        // Real games carry odd tables (packers, DRM wrappers); fall back to goblin's permissive
        // mode rather than lose the whole image.
        match PE::parse_with_opts(bytes, &strict) {
            Ok(pe) => Ok(Parsed {
                bytes,
                pe,
                opts: strict,
            }),
            Err(first) => {
                let mut permissive = strict;
                permissive.parse_mode = ParseMode::Permissive;
                match PE::parse_with_opts(bytes, &permissive) {
                    Ok(pe) => Ok(Parsed {
                        bytes,
                        pe,
                        opts: permissive,
                    }),
                    Err(_) => Err(PeError::Malformed(first.to_string())),
                }
            }
        }
    }

    pub(crate) fn file_alignment(&self) -> u32 {
        self.pe
            .header
            .optional_header
            .map_or(0x200, |o| o.windows_fields.file_alignment)
    }

    /// The file offset of an RVA, if a section maps it.
    pub(crate) fn offset(&self, rva: u32) -> Option<usize> {
        goblin::pe::utils::find_offset(
            rva as usize,
            &self.pe.sections,
            self.file_alignment(),
            &self.opts,
        )
    }

    /// `len` bytes at an RVA, if they lie inside the file.
    pub(crate) fn slice(&self, rva: u32, len: usize) -> Option<&'a [u8]> {
        let off = self.offset(rva)?;
        self.bytes.get(off..off.checked_add(len)?)
    }

    /// A NUL-terminated ASCII string at an RVA (at most 256 bytes).
    fn cstr(&self, rva: u32) -> Option<String> {
        let off = self.offset(rva)?;
        let tail = self.bytes.get(off..)?;
        let end = tail.iter().take(256).position(|&b| b == 0)?;
        let s = std::str::from_utf8(&tail[..end]).ok()?;
        (!s.is_empty()).then(|| s.to_owned())
    }

    fn delay_imports(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let Some(dd) = self
            .pe
            .header
            .optional_header
            .and_then(|o| o.data_directories.get_delay_import_descriptor().copied())
        else {
            return out;
        };
        let image_base = self.pe.image_base;
        for i in 0..MAX_DELAY_DESCRIPTORS {
            let Some(d) = self.slice(dd.virtual_address.wrapping_add((i * 32) as u32), 32) else {
                break;
            };
            let attributes = u32_at(d, 0);
            let name = u32_at(d, 4);
            if name == 0 {
                break;
            }
            // Attributes bit 0 = RVA-based; old (VC6) descriptors hold virtual addresses.
            let name_rva = if attributes & 1 == 1 {
                Some(name)
            } else {
                u64::from(name)
                    .checked_sub(image_base)
                    .and_then(|r| u32::try_from(r).ok())
            };
            if let Some(n) = name_rva.and_then(|r| self.cstr(r)) {
                out.insert(n.to_ascii_lowercase());
            }
        }
        out
    }

    /// Initialized-data sections that are neither code nor the resource/relocation tables.
    fn data_sections(&self) -> impl Iterator<Item = &'a [u8]> + '_ {
        const CNT_INITIALIZED_DATA: u32 = 0x0000_0040;
        const MEM_EXECUTE: u32 = 0x2000_0000;
        self.pe.sections.iter().filter_map(move |s: &SectionTable| {
            let name = section_name(s);
            if s.characteristics & CNT_INITIALIZED_DATA == 0
                || s.characteristics & MEM_EXECUTE != 0
                || name == ".rsrc"
                || name == ".reloc"
            {
                return None;
            }
            let start = s.pointer_to_raw_data as usize;
            let end = start.checked_add(s.size_of_raw_data as usize)?;
            self.bytes.get(start..end.min(self.bytes.len()))
        })
    }

    /// The image's facts. `deep` also searches the data sections for DLL names and Direct3D ≤ 7
    /// GUIDs, and the whole file for Unreal's branch string; the scan does that for the entry
    /// executable (and Unreal's shipping executable) only, not for every DLL beside them.
    pub(crate) fn info(&self, deep: bool) -> PeInfo {
        let coff = &self.pe.header.coff_header;
        let size_of_image = self
            .pe
            .header
            .optional_header
            .map_or(0, |o| o.windows_fields.size_of_image);
        let mut dll_strings = BTreeSet::new();
        let mut d3d7_iids = false;
        if deep {
            for data in self.data_sections() {
                find_dll_names(data, &mut dll_strings);
                d3d7_iids |= D3D7_IIDS.iter().any(|g| contains(data, g));
            }
        }
        let file_version = self
            .pe
            .resource_data
            .and_then(|r| r.version_info)
            .and_then(|v| v.fixed_info)
            .filter(|f| f.is_valid())
            .map(|f| {
                // From the raw fields: goblin 0.10.7's `file_version()` reads `file_date_*`.
                let v = goblin::pe::resource::VersionField::from_ms_ls(
                    f.file_version_ms,
                    f.file_version_ls,
                );
                [v.major, v.minor, v.build, v.revision]
            });
        PeInfo {
            machine: Machine::from_raw(coff.machine),
            is_dll: self.pe.is_lib,
            stamp: PeStamp {
                time_date_stamp: coff.time_date_stamp,
                size_of_image,
            },
            imports: self
                .pe
                .libraries
                .iter()
                .map(|l| l.to_ascii_lowercase())
                .collect(),
            delay_imports: self.delay_imports(),
            dll_strings,
            sections: self.pe.sections.iter().map(section_name).collect(),
            dotnet: self
                .pe
                .header
                .optional_header
                .and_then(|o| o.data_directories.get_clr_runtime_header().copied())
                .is_some_and(|d| d.size > 0),
            d3d7_iids,
            unreal_branch: if deep {
                unreal_branch(self.bytes)
            } else {
                None
            },
            file_version,
        }
    }
}

/// Parses one PE image, data strings included.
pub fn parse_pe(bytes: &[u8]) -> Result<PeInfo, PeError> {
    Ok(Parsed::parse(bytes)?.info(true))
}

/// Parses one PE image's headers and import tables only (`dll_strings` stays empty).
pub fn parse_pe_links(bytes: &[u8]) -> Result<PeInfo, PeError> {
    Ok(Parsed::parse(bytes)?.info(false))
}

fn section_name(s: &SectionTable) -> String {
    match &s.real_name {
        Some(n) => n.clone(),
        None => {
            let end = s.name.iter().position(|&b| b == 0).unwrap_or(s.name.len());
            String::from_utf8_lossy(&s.name[..end]).into_owned()
        }
    }
}

pub(crate) fn u32_at(b: &[u8], off: usize) -> u32 {
    b.get(off..off + 4)
        .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

pub(crate) fn u16_at(b: &[u8], off: usize) -> u16 {
    b.get(off..off + 2)
        .map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

/// Collects `<name>.dll` strings (ASCII and UTF-16LE, any case) from `data`.
pub(crate) fn find_dll_names(data: &[u8], out: &mut BTreeSet<String>) {
    // ASCII: find ".dll", walk back over name bytes.
    let mut i = 0;
    while i + 4 <= data.len() && out.len() < MAX_DLL_STRINGS {
        if data[i] == b'.' && data[i + 1..i + 4].eq_ignore_ascii_case(b"dll") {
            let end = i + 4;
            // The name must end there (NUL, quote, space …), not continue (`foo.dllx`).
            if data.get(end).is_none_or(|&b| !name_byte(b)) {
                let mut start = i;
                while start > 0 && name_byte(data[start - 1]) && i - start < 64 {
                    start -= 1;
                }
                if start < i {
                    let name = String::from_utf8_lossy(&data[start..end]).to_ascii_lowercase();
                    out.insert(name);
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    // UTF-16LE: ". 0 d 0 l 0 l 0", 2-byte aligned as compilers lay out `L"…"` strings.
    let mut i = 0;
    while i + 8 <= data.len() && out.len() < MAX_DLL_STRINGS {
        if i % 2 == 0
            && data[i] == b'.'
            && data[i + 1] == 0
            && data[i + 2].eq_ignore_ascii_case(&b'd')
            && data[i + 3] == 0
            && data[i + 4].eq_ignore_ascii_case(&b'l')
            && data[i + 5] == 0
            && data[i + 6].eq_ignore_ascii_case(&b'l')
            && data[i + 7] == 0
        {
            let end = i + 8;
            let next_is_name = data
                .get(end..end + 2)
                .is_some_and(|w| w[1] == 0 && name_byte(w[0]));
            if !next_is_name {
                let mut start = i;
                while start >= 2
                    && data[start - 1] == 0
                    && name_byte(data[start - 2])
                    && (i - start) / 2 < 64
                {
                    start -= 2;
                }
                if start < i {
                    let name: String = data[start..end]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| char::from(c[0]).to_ascii_lowercase())
                        .collect();
                    out.insert(name);
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
}

/// A GUID in its in-memory layout (Data1–3 little endian, Data4 as bytes).
const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let a = d1.to_le_bytes();
    let b = d2.to_le_bytes();
    let c = d3.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5],
        d4[6], d4[7],
    ]
}

/// `IID_IDirect3D`, `IID_IDirect3D2`, `IID_IDirect3D3`, `IID_IDirect3D7` and
/// `IID_IDirect3DDevice7` (ddraw.h / d3d.h): a ddraw program that names them draws in 3D.
const D3D7_IIDS: [[u8; 16]; 5] = [
    guid(
        0x3bba_0080,
        0x2421,
        0x11cf,
        [0xa3, 0x1a, 0x00, 0xaa, 0x00, 0xb9, 0x33, 0x56],
    ),
    guid(
        0x6aae_1ec1,
        0x662a,
        0x11d0,
        [0x88, 0x9d, 0x00, 0xaa, 0x00, 0xbb, 0xb7, 0x6a],
    ),
    guid(
        0xbb22_3240,
        0xe72b,
        0x11d0,
        [0xa9, 0xb4, 0x00, 0xaa, 0x00, 0xc0, 0x99, 0x3e],
    ),
    guid(
        0xf504_9e77,
        0x4861,
        0x11d2,
        [0xa4, 0x07, 0x00, 0xa0, 0xc9, 0x06, 0x29, 0xa8],
    ),
    guid(
        0xf504_9e79,
        0x4861,
        0x11d2,
        [0xa4, 0x07, 0x00, 0xa0, 0xc9, 0x06, 0x29, 0xa8],
    ),
];

/// Unreal Engine embeds its branch (`++UE5+Release-5.3`) as ASCII or as UTF-16 (TCHAR).
fn unreal_branch(bytes: &[u8]) -> Option<String> {
    const ASCII: &[u8] = b"++UE";
    const WIDE: &[u8] = b"+\0+\0U\0E\0";
    let take = |start: usize, step: usize| -> String {
        bytes[start..]
            .iter()
            .step_by(step)
            .take(48)
            .take_while(|&&b| b.is_ascii_graphic())
            .map(|&b| char::from(b))
            .collect()
    };
    if let Some(p) = find(bytes, ASCII) {
        let s = take(p, 1);
        if s.len() > 6 {
            return Some(s);
        }
    }
    if let Some(p) = find(bytes, WIDE) {
        let s = take(p, 2);
        if s.len() > 6 {
            return Some(s);
        }
    }
    None
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dll_names_ascii_and_wide() {
        let mut data = b"\0\0LoadLibrary\0vulkan-1.dll\0D3D11.DLL\0notadll.dllx\0".to_vec();
        if data.len() % 2 == 1 {
            data.push(0);
        }
        data.extend_from_slice(&[0, 0]);
        for c in "opengl32.dll".encode_utf16() {
            data.extend_from_slice(&c.to_le_bytes());
        }
        data.extend_from_slice(&[0, 0]);
        let mut out = BTreeSet::new();
        find_dll_names(&data, &mut out);
        assert_eq!(
            out.into_iter().collect::<Vec<_>>(),
            ["d3d11.dll", "opengl32.dll", "vulkan-1.dll"]
        );
    }

    #[test]
    fn machines() {
        assert_eq!(Machine::from_raw(0x14c).bitness(), Some(Bitness::X86));
        assert_eq!(Machine::from_raw(0x8664).bitness(), Some(Bitness::X64));
        assert_eq!(Machine::from_raw(0xaa64).bitness(), None);
        assert_eq!(Machine::from_raw(0xaa64).cpu_arch(), Some(CpuArch::Arm64));
        assert_eq!(Machine::from_raw(0x1234).key(), "0x1234");
    }

    #[test]
    fn unreal_branch_strings() {
        let mut b = b"xx++UE4+Release-4.27\0yy".to_vec();
        assert_eq!(unreal_branch(&b).as_deref(), Some("++UE4+Release-4.27"));
        b.clear();
        for c in "zz++UE5+Release-5.3\0".encode_utf16() {
            b.extend_from_slice(&c.to_le_bytes());
        }
        assert_eq!(unreal_branch(&b).as_deref(), Some("++UE5+Release-5.3"));
        assert_eq!(unreal_branch(b"++UE"), None);
    }

    #[test]
    fn not_a_pe() {
        assert!(matches!(parse_pe(b"ELF"), Err(PeError::NotPe(_))));
        let mut junk = vec![0u8; 0x80];
        junk[0] = b'M';
        junk[1] = b'Z';
        assert!(matches!(parse_pe(&junk), Err(PeError::Malformed(_))));
    }
}
