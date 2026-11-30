//! The resource tree (`.rsrc`): type → name → language → data. Bounded and bounds-checked, so a
//! hostile or truncated table yields fewer resources, never a panic or a loop.

use crate::image::{Parsed, u16_at, u32_at};

/// `RT_ICON`, `RT_GROUP_ICON`.
pub const RT_ICON: u16 = 3;
pub const RT_GROUP_ICON: u16 = 14;

/// Most entries read from one directory, and resources in all.
const MAX_DIR_ENTRIES: usize = 4096;
const MAX_RESOURCES: usize = 65_536;

/// A resource name or type: a numeric id or a string.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ResName {
    Id(u16),
    Name(String),
}

impl std::fmt::Display for ResName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResName::Id(i) => write!(f, "#{i}"),
            ResName::Name(n) => f.write_str(n),
        }
    }
}

/// One leaf of the tree.
#[derive(Debug, Clone)]
pub struct Resource<'a> {
    pub name: ResName,
    pub lang: u16,
    pub data: &'a [u8],
}

struct Walker<'p, 'a> {
    p: &'p Parsed<'a>,
    /// File offset of the resource directory root.
    root: usize,
}

impl<'a> Walker<'_, 'a> {
    fn bytes_at(&self, rel: u32, len: usize) -> Option<&'a [u8]> {
        let start = self.root.checked_add(rel as usize)?;
        self.p.bytes.get(start..start.checked_add(len)?)
    }

    fn name(&self, field: u32) -> ResName {
        if field & 0x8000_0000 == 0 {
            return ResName::Id((field & 0xffff) as u16);
        }
        let rel = field & 0x7fff_ffff;
        let Some(len) = self.bytes_at(rel, 2).map(|b| u16_at(b, 0) as usize) else {
            return ResName::Name(String::new());
        };
        let units: Vec<u16> = self
            .bytes_at(rel + 2, len * 2)
            .map(|b| {
                b.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .collect()
            })
            .unwrap_or_default();
        ResName::Name(String::from_utf16_lossy(&units))
    }

    /// The `(name, data field)` entries of the directory at `rel`.
    fn dir(&self, rel: u32) -> Vec<(u32, u32)> {
        let Some(h) = self.bytes_at(rel, 16) else {
            return Vec::new();
        };
        let n = (u16_at(h, 12) as usize + u16_at(h, 14) as usize).min(MAX_DIR_ENTRIES);
        (0..n)
            .map_while(|i| {
                let e = self.bytes_at(rel + 16 + (i as u32) * 8, 8)?;
                Some((u32_at(e, 0), u32_at(e, 4)))
            })
            .collect()
    }

    fn leaf(&self, field: u32) -> Option<&'a [u8]> {
        if field & 0x8000_0000 != 0 {
            return None;
        }
        let e = self.bytes_at(field, 16)?;
        // IMAGE_RESOURCE_DATA_ENTRY.OffsetToData is an RVA, not a directory offset.
        self.p.slice(u32_at(e, 0), u32_at(e, 4) as usize)
    }
}

/// Every resource of the numeric type `ty`, in table order: named entries first, then ids
/// ascending, which is the order Windows' own lookups use.
pub(crate) fn resources<'a>(p: &Parsed<'a>, ty: u16) -> Vec<Resource<'a>> {
    let mut out = Vec::new();
    let Some(dd) =
        p.pe.header
            .optional_header
            .and_then(|o| o.data_directories.get_resource_table().copied())
    else {
        return out;
    };
    let Some(root) = p.offset(dd.virtual_address) else {
        return out;
    };
    let w = Walker { p, root };
    for (tname, tdata) in w.dir(0) {
        if w.name(tname) != ResName::Id(ty) || tdata & 0x8000_0000 == 0 {
            continue;
        }
        for (nname, ndata) in w.dir(tdata & 0x7fff_ffff) {
            if ndata & 0x8000_0000 == 0 {
                continue;
            }
            let name = w.name(nname);
            for (lname, ldata) in w.dir(ndata & 0x7fff_ffff) {
                if out.len() >= MAX_RESOURCES {
                    return out;
                }
                if let Some(data) = w.leaf(ldata) {
                    out.push(Resource {
                        name: name.clone(),
                        lang: (lname & 0xffff) as u16,
                        data,
                    });
                }
            }
        }
    }
    out
}
