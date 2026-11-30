//! `RT_GROUP_ICON` extraction to [`IconImage`] (ARCHITECTURE §15.3; consumed by `wtm-shim` and
//! `wtm-export` through the core, §3.2).
//!
//! The application icon is the first `RT_GROUP_ICON` in resource order (what Explorer shows).
//! From its entries the largest image wins, then the deepest colour; each entry is an `RT_ICON`
//! that holds either a PNG (the 256² icons) or a DIB with its AND mask. Images above
//! [`IconImage::MAX_EDGE`] are skipped.

use crate::PeError;
use crate::image::{Parsed, u16_at, u32_at};
use crate::rsrc::{RT_GROUP_ICON, RT_ICON, ResName, Resource, resources};
use wtm_model::IconImage;

/// One entry of an icon group, as the group declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconEntryInfo {
    /// The group's resource name (`#1`, `MAINICON`).
    pub group: String,
    /// The `RT_ICON` id.
    pub id: u16,
    /// Declared size; `0` in the group means 256.
    pub width: u32,
    pub height: u32,
    pub bit_count: u16,
    /// The `RT_ICON` data is a PNG (else a DIB). `None` when the `RT_ICON` is missing.
    pub png: Option<bool>,
    pub bytes: u32,
}

/// Why one icon image does not decode.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IconDecodeError {
    #[error("PNG: {0}")]
    Png(String),
    #[error("DIB: {0}")]
    Dib(&'static str),
    #[error(transparent)]
    Image(#[from] wtm_model::IconError),
    #[error("the group names RT_ICON {0}, which is missing")]
    Missing(u16),
}

/// The entries of every icon group, in resource order.
pub fn icon_entries(pe_bytes: &[u8]) -> Result<Vec<IconEntryInfo>, PeError> {
    let p = Parsed::parse(pe_bytes)?;
    let icons = resources(&p, RT_ICON);
    let mut out = Vec::new();
    for g in resources(&p, RT_GROUP_ICON) {
        for e in group_entries(&g) {
            let data = icon_data(&icons, e.id, g.lang);
            out.push(IconEntryInfo {
                group: g.name.to_string(),
                png: data.map(is_png),
                ..e
            });
        }
    }
    Ok(out)
}

/// One icon entry with its decoded image, or why it does not decode.
pub type DecodedEntry = (IconEntryInfo, Result<IconImage, IconDecodeError>);

/// Every entry of every icon group with its decoded image (or why it does not decode), in
/// resource order: for diagnostics and for checking a whole icon set.
pub fn icon_images(pe_bytes: &[u8]) -> Result<Vec<DecodedEntry>, PeError> {
    let p = Parsed::parse(pe_bytes)?;
    let icons = resources(&p, RT_ICON);
    let mut out = Vec::new();
    for g in resources(&p, RT_GROUP_ICON) {
        for e in group_entries(&g) {
            let data = icon_data(&icons, e.id, g.lang);
            let decoded = match data {
                Some(d) => decode_icon_image(d),
                None => Err(IconDecodeError::Missing(e.id)),
            };
            out.push((
                IconEntryInfo {
                    png: data.map(is_png),
                    ..e
                },
                decoded,
            ));
        }
    }
    Ok(out)
}

/// The application icon: the best image of the first icon group, or `None` when the image has
/// no icon group (or none of its images decodes).
pub fn icon(pe_bytes: &[u8]) -> Result<Option<IconImage>, PeError> {
    let p = Parsed::parse(pe_bytes)?;
    let icons = resources(&p, RT_ICON);
    let Some(group) = resources(&p, RT_GROUP_ICON).into_iter().next() else {
        return Ok(None);
    };
    let mut entries = group_entries(&group);
    // Largest declared size first, then deepest colour; the first image that decodes wins.
    entries.sort_by_key(|e| std::cmp::Reverse((e.width * e.height, e.bit_count)));
    Ok(entries.iter().find_map(|e| {
        let data = icon_data(&icons, e.id, group.lang)?;
        decode_icon_image(data).ok()
    }))
}

/// Reads a file and returns its application icon (`icon`).
pub fn icon_from_file(path: &std::path::Path) -> Result<Option<IconImage>, PeError> {
    let bytes = crate::read_pe_file(path)?;
    icon(&bytes)
}

fn group_entries(g: &Resource<'_>) -> Vec<IconEntryInfo> {
    let d = g.data;
    // GRPICONDIR: reserved, type (1 = icon), count; then 14-byte GRPICONDIRENTRYs.
    if d.len() < 6 || u16_at(d, 2) != 1 {
        return Vec::new();
    }
    let count = u16_at(d, 4) as usize;
    (0..count)
        .map_while(|i| {
            let e = d.get(6 + i * 14..6 + i * 14 + 14)?;
            let edge = |b: u8| if b == 0 { 256 } else { u32::from(b) };
            Some(IconEntryInfo {
                group: g.name.to_string(),
                id: u16_at(e, 12),
                width: edge(e[0]),
                height: edge(e[1]),
                bit_count: u16_at(e, 6),
                png: None,
                bytes: u32_at(e, 8),
            })
        })
        .collect()
}

/// The `RT_ICON` with this id, preferring the group's language.
fn icon_data<'a>(icons: &[Resource<'a>], id: u16, lang: u16) -> Option<&'a [u8]> {
    let mut matching = icons.iter().filter(|r| r.name == ResName::Id(id));
    let first = matching.clone().next()?;
    Some(matching.find(|r| r.lang == lang).unwrap_or(first).data)
}

fn is_png(data: &[u8]) -> bool {
    data.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// Decodes one `RT_ICON` (or `.ico` image) blob: PNG or DIB.
pub fn decode_icon_image(data: &[u8]) -> Result<IconImage, IconDecodeError> {
    if is_png(data) {
        decode_png(data)
    } else {
        decode_dib(data)
    }
}

fn decode_png(data: &[u8]) -> Result<IconImage, IconDecodeError> {
    let png_err = |e: png::DecodingError| IconDecodeError::Png(e.to_string());
    let mut dec =
        png::Decoder::new_with_limits(std::io::Cursor::new(data), png::Limits { bytes: 64 << 20 });
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().map_err(png_err)?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w > IconImage::MAX_EDGE || h > IconImage::MAX_EDGE {
        return Err(wtm_model::IconError::TooLarge {
            width: w,
            height: h,
        }
        .into());
    }
    let size = reader
        .output_buffer_size()
        .ok_or(IconDecodeError::Png("image too large".into()))?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(png_err)?;
    let px = (info.width as usize) * (info.height as usize);
    let mut rgba = Vec::with_capacity(px * 4);
    for y in 0..info.height as usize {
        let row = &buf[y * info.line_size..];
        for x in 0..info.width as usize {
            match info.color_type {
                png::ColorType::Rgba => rgba.extend_from_slice(&row[x * 4..x * 4 + 4]),
                png::ColorType::Rgb => {
                    rgba.extend_from_slice(&row[x * 3..x * 3 + 3]);
                    rgba.push(255);
                }
                png::ColorType::GrayscaleAlpha => {
                    let (g, a) = (row[x * 2], row[x * 2 + 1]);
                    rgba.extend_from_slice(&[g, g, g, a]);
                }
                png::ColorType::Grayscale => {
                    let g = row[x];
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
                // normalize_to_color8 expands palettes.
                png::ColorType::Indexed => {
                    return Err(IconDecodeError::Png("palette was not expanded".into()));
                }
            }
        }
    }
    Ok(IconImage::new(info.width, info.height, rgba)?)
}

/// A DIB as icons store it: a `BITMAPINFOHEADER` whose height counts the colour (XOR) rows and
/// the 1-bit AND mask rows, both bottom-up, rows padded to 4 bytes.
fn decode_dib(data: &[u8]) -> Result<IconImage, IconDecodeError> {
    let err = IconDecodeError::Dib;
    let hdr = u32_at(data, 0) as usize;
    if hdr < 40 || data.len() < hdr {
        return Err(err("short header"));
    }
    let i32_at = |off: usize| u32_at(data, off) as i32;
    let w = i32_at(4).unsigned_abs();
    let full_h = i32_at(8);
    let h = full_h.unsigned_abs() / 2;
    let top_down = full_h < 0;
    let bpp = u16_at(data, 14);
    let compression = u32_at(data, 16);
    let clr_used = u32_at(data, 32) as usize;
    if w == 0 || h == 0 {
        return Err(err("zero size"));
    }
    if w > IconImage::MAX_EDGE || h > IconImage::MAX_EDGE {
        return Err(wtm_model::IconError::TooLarge {
            width: w,
            height: h,
        }
        .into());
    }
    // BI_RGB, or BI_BITFIELDS for 16/32 bpp (masks follow a 40-byte header).
    let (masks, mut off) = match compression {
        0 => (None, hdr),
        3 if bpp == 16 || bpp == 32 => {
            // The masks sit at offset 40: after a BITMAPINFOHEADER, or inside a V4/V5 header.
            let m = [u32_at(data, 40), u32_at(data, 44), u32_at(data, 48)];
            (Some(m), if hdr == 40 { hdr + 12 } else { hdr })
        }
        _ => return Err(err("compressed DIBs are not icons")),
    };
    let palette: Vec<[u8; 4]> = if bpp <= 8 {
        let n = if clr_used == 0 {
            1usize << bpp
        } else {
            clr_used.min(256)
        };
        let p = data
            .get(off..off + n * 4)
            .ok_or(err("short palette"))?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| [c[2], c[1], c[0], 255])
            .collect();
        off += n * 4;
        p
    } else {
        Vec::new()
    };
    if !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return Err(err("unsupported bit depth"));
    }
    let (wu, hu) = (w as usize, h as usize);
    let stride = (wu * bpp as usize).div_ceil(32) * 4;
    let xor = data
        .get(off..off + stride * hu)
        .ok_or(err("short pixels"))?;
    let and_stride = wu.div_ceil(32) * 4;
    let and = data.get(off + stride * hu..off + stride * hu + and_stride * hu);
    let row_of = |y: usize| if top_down { y } else { hu - 1 - y };
    let mut rgba = Vec::with_capacity(wu * hu * 4);
    let channel = |v: u32, mask: u32| -> u8 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let max = mask >> shift;
        (((v & mask) >> shift) * 255 / max.max(1)) as u8
    };
    for y in 0..hu {
        let r = row_of(y);
        let row = &xor[r * stride..(r + 1) * stride];
        for x in 0..wu {
            let px = match bpp {
                32 => {
                    let p = &row[x * 4..x * 4 + 4];
                    match masks {
                        Some([rm, gm, bm]) => {
                            let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                            [channel(v, rm), channel(v, gm), channel(v, bm), p[3]]
                        }
                        None => [p[2], p[1], p[0], p[3]],
                    }
                }
                24 => {
                    let p = &row[x * 3..x * 3 + 3];
                    [p[2], p[1], p[0], 255]
                }
                16 => {
                    let v = u32::from(u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]));
                    let [rm, gm, bm] = masks.unwrap_or([0x7c00, 0x03e0, 0x001f]);
                    [channel(v, rm), channel(v, gm), channel(v, bm), 255]
                }
                _ => {
                    let bits = bpp as usize;
                    let bit = x * bits;
                    let byte = row[bit / 8];
                    let idx = (byte >> (8 - bits - bit % 8)) & ((1u16 << bits) - 1) as u8;
                    *palette
                        .get(idx as usize)
                        .ok_or(err("index outside the palette"))?
                }
            };
            rgba.extend_from_slice(&px);
        }
    }
    // Alpha: a 32-bpp image carries its own unless every alpha byte is 0 (old XP-style icons);
    // otherwise the AND mask makes a pixel transparent.
    let own_alpha = bpp == 32 && rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    if !own_alpha {
        for y in 0..hu {
            for x in 0..wu {
                let transparent = and.is_some_and(|m| {
                    let r = row_of(y);
                    (m[r * and_stride + x / 8] >> (7 - x % 8)) & 1 == 1
                });
                rgba[(y * wu + x) * 4 + 3] = if transparent { 0 } else { 255 };
            }
        }
    }
    Ok(IconImage::new(w, h, rgba)?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A 2×2 icon DIB at `bpp` with the given pixels (RGBA, top row first) and AND mask bits.
    pub(crate) fn dib(bpp: u16, px: &[[u8; 4]; 4], and: [bool; 4]) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend_from_slice(&40u32.to_le_bytes());
        d.extend_from_slice(&2i32.to_le_bytes());
        d.extend_from_slice(&4i32.to_le_bytes()); // XOR + AND rows
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&bpp.to_le_bytes());
        d.extend_from_slice(&[0u8; 24]); // compression .. clr_important
        let rows_bottom_up = [[px[2], px[3]], [px[0], px[1]]];
        match bpp {
            32 => {
                for row in rows_bottom_up {
                    for p in row {
                        d.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
                    }
                }
            }
            24 => {
                for row in rows_bottom_up {
                    for p in row {
                        d.extend_from_slice(&[p[2], p[1], p[0]]);
                    }
                    d.extend_from_slice(&[0, 0]); // pad 6 → 8
                }
            }
            _ => unreachable!(),
        }
        let and_rows = [[and[2], and[3]], [and[0], and[1]]];
        for row in and_rows {
            let byte = (u8::from(row[0]) << 7) | (u8::from(row[1]) << 6);
            d.extend_from_slice(&[byte, 0, 0, 0]);
        }
        d
    }

    #[test]
    fn dib_32bpp_uses_its_alpha() {
        let px = [
            [255, 0, 0, 255],
            [0, 255, 0, 128],
            [0, 0, 255, 0],
            [9, 9, 9, 255],
        ];
        let img = decode_icon_image(&dib(32, &px, [false; 4])).unwrap();
        assert_eq!((img.width, img.height), (2, 2));
        for (i, want) in px.iter().enumerate() {
            assert_eq!(
                img.pixel((i % 2) as u32, (i / 2) as u32),
                Some(*want),
                "{i}"
            );
        }
    }

    #[test]
    fn dib_24bpp_takes_alpha_from_the_and_mask() {
        let px = [
            [10, 20, 30, 0],
            [40, 50, 60, 0],
            [70, 80, 90, 0],
            [1, 2, 3, 0],
        ];
        let img = decode_icon_image(&dib(24, &px, [false, true, true, false])).unwrap();
        assert_eq!(img.pixel(0, 0), Some([10, 20, 30, 255]));
        assert_eq!(img.pixel(1, 0), Some([40, 50, 60, 0]));
        assert_eq!(img.pixel(0, 1), Some([70, 80, 90, 0]));
        assert_eq!(img.pixel(1, 1), Some([1, 2, 3, 255]));
    }

    #[test]
    fn dib_32bpp_without_alpha_falls_back_to_the_mask() {
        let px = [[1, 1, 1, 0], [2, 2, 2, 0], [3, 3, 3, 0], [4, 4, 4, 0]];
        let img = decode_icon_image(&dib(32, &px, [true, false, false, false])).unwrap();
        assert_eq!(img.pixel(0, 0), Some([1, 1, 1, 0]));
        assert_eq!(img.pixel(1, 1), Some([4, 4, 4, 255]));
    }

    #[test]
    fn broken_images_are_errors() {
        assert!(decode_icon_image(b"").is_err());
        assert!(decode_icon_image(b"\x89PNG\r\n\x1a\nbroken").is_err());
        let mut short = dib(32, &[[0; 4]; 4], [false; 4]);
        short.truncate(50);
        assert_eq!(
            decode_icon_image(&short),
            Err(IconDecodeError::Dib("short pixels"))
        );
    }
}
