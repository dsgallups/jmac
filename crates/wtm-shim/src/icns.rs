//! `AppIcon.icns` from an [`IconImage`] (ARCHITECTURE §15.3, M1 form).
//!
//! The icon is padded to a square (centred on transparency), resampled with exact area
//! averaging over premultiplied alpha, and stored as PNG entries of every size Finder, the Dock
//! and Cmd-Tab ask for (16 to 1024 px, 1x and 2x). The Tahoe squircle composite of §15.3 is
//! WP-5.4's; this writer only needs a valid, deterministic `.icns`. Without a game icon a plain
//! placeholder (a rounded square in a colour derived from the slug) is used, so the Dock never
//! shows a blank.

use sha2::{Digest as _, Sha256};
use wtm_model::IconImage;

/// The icns entries written: (OSType, edge in pixels).
pub const ENTRIES: [(&[u8; 4], u32); 10] = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"ic11", 32),
    (b"icp6", 64),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic13", 256),
    (b"ic09", 512),
    (b"ic14", 512),
];
/// The 1024 px entry (`ic10`, 512@2x).
pub const LARGEST: (&[u8; 4], u32) = (b"ic10", 1024);

/// The square, centred, premultiplied-alpha copy of `img` as f32 RGBA.
fn square_premultiplied(img: &IconImage) -> (u32, Vec<f32>) {
    let edge = img.width.max(img.height);
    let ox = (edge - img.width) / 2;
    let oy = (edge - img.height) / 2;
    let mut out = vec![0f32; (edge as usize) * (edge as usize) * 4];
    for y in 0..img.height {
        for x in 0..img.width {
            let Some([r, g, b, a]) = img.pixel(x, y) else {
                continue;
            };
            let af = f32::from(a) / 255.0;
            let i = (((y + oy) as usize) * edge as usize + (x + ox) as usize) * 4;
            out[i] = f32::from(r) * af;
            out[i + 1] = f32::from(g) * af;
            out[i + 2] = f32::from(b) * af;
            out[i + 3] = f32::from(a);
        }
    }
    (edge, out)
}

/// Exact area-average resampling of a square premultiplied image to `size`² straight RGBA8.
fn resample(edge: u32, src: &[f32], size: u32) -> Vec<u8> {
    let scale = f64::from(edge) / f64::from(size);
    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    // Per destination column/row: the source span it covers, as (index, weight) pairs.
    let spans: Vec<Vec<(usize, f64)>> = (0..size)
        .map(|d| {
            let a = f64::from(d) * scale;
            let b = a + scale;
            let mut v = Vec::new();
            let mut s = a.floor() as u32;
            while f64::from(s) < b && s < edge {
                let lo = a.max(f64::from(s));
                let hi = b.min(f64::from(s) + 1.0);
                if hi > lo {
                    v.push((s as usize, hi - lo));
                }
                s += 1;
            }
            v
        })
        .collect();
    for (dy, ys) in spans.iter().enumerate() {
        for (dx, xs) in spans.iter().enumerate() {
            let mut acc = [0f64; 4];
            let mut wsum = 0f64;
            for &(sy, wy) in ys {
                for &(sx, wx) in xs {
                    let w = wx * wy;
                    let i = (sy * edge as usize + sx) * 4;
                    for c in 0..4 {
                        acc[c] += f64::from(src[i + c]) * w;
                    }
                    wsum += w;
                }
            }
            if wsum <= 0.0 {
                continue;
            }
            let a = acc[3] / wsum;
            let o = (dy * size as usize + dx) * 4;
            if a > 0.0 {
                let af = a / 255.0;
                for c in 0..3 {
                    out[o + c] = ((acc[c] / wsum) / af).round().clamp(0.0, 255.0) as u8;
                }
            }
            out[o + 3] = a.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn png(size: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, size, size);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(rgba).map_err(|e| e.to_string())?;
        w.finish().map_err(|e| e.to_string())?;
    }
    Ok(out)
}

fn push_entry(buf: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) -> Result<(), String> {
    let len = u32::try_from(data.len() + 8).map_err(|_| "icon entry too large".to_owned())?;
    buf.extend_from_slice(ty);
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(data);
    Ok(())
}

/// Encodes `img` as an `.icns` file (deterministic: the same image gives the same bytes).
pub fn encode(img: &IconImage) -> Result<Vec<u8>, String> {
    let (edge, src) = square_premultiplied(img);
    let mut body = Vec::new();
    let mut cache: Vec<(u32, Vec<u8>)> = Vec::new();
    for (ty, size) in ENTRIES.iter().copied().chain(std::iter::once(LARGEST)) {
        let data = match cache.iter().find(|(s, _)| *s == size) {
            Some((_, d)) => d.clone(),
            None => {
                let d = png(size, &resample(edge, &src, size))?;
                cache.push((size, d.clone()));
                d
            }
        };
        push_entry(&mut body, ty, &data)?;
    }
    let total = u32::try_from(body.len() + 8).map_err(|_| "icon too large".to_owned())?;
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// The entries of an `.icns` file: (OSType, payload). `None` if it is malformed.
pub fn parse(bytes: &[u8]) -> Option<Vec<([u8; 4], Vec<u8>)>> {
    if bytes.len() < 8 || &bytes[..4] != b"icns" {
        return None;
    }
    let total = u32::from_be_bytes(bytes[4..8].try_into().ok()?) as usize;
    if total != bytes.len() {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 8;
    while i < total {
        let ty: [u8; 4] = bytes.get(i..i + 4)?.try_into().ok()?;
        let len = u32::from_be_bytes(bytes.get(i + 4..i + 8)?.try_into().ok()?) as usize;
        if len < 8 {
            return None;
        }
        out.push((ty, bytes.get(i + 8..i + len)?.to_vec()));
        i += len;
    }
    Some(out)
}

/// A placeholder icon for a game without one: a rounded square in a colour derived from `seed`
/// (the slug), with a soft vertical gradient.
pub fn placeholder(seed: &str) -> IconImage {
    const N: u32 = 256;
    let h = Sha256::digest(seed.as_bytes());
    let base = [h[0] / 2 + 64, h[1] / 2 + 64, h[2] / 2 + 64];
    let radius = 56.0f32;
    let inset = 24.0f32;
    let mut rgba = vec![0u8; (N * N * 4) as usize];
    for y in 0..N {
        for x in 0..N {
            // Signed distance to a rounded rectangle, for a one-pixel antialiased edge.
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let half = (N as f32 - 2.0 * inset) / 2.0;
            let c = N as f32 / 2.0;
            let qx = ((fx - c).abs() - (half - radius)).max(0.0);
            let qy = ((fy - c).abs() - (half - radius)).max(0.0);
            let d = (qx * qx + qy * qy).sqrt() - radius;
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let shade = 1.15 - 0.3 * (fy / N as f32);
            let i = ((y * N + x) * 4) as usize;
            for k in 0..3 {
                rgba[i + k] = (f32::from(base[k]) * shade).round().clamp(0.0, 255.0) as u8;
            }
            rgba[i + 3] = (cover * 255.0).round() as u8;
        }
    }
    // N×N RGBA by construction.
    IconImage {
        width: N,
        height: N,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(png_bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let dec = png::Decoder::new(std::io::Cursor::new(png_bytes));
        let mut r = dec.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        buf.truncate(info.buffer_size());
        (info.width, info.height, buf)
    }

    #[test]
    fn a_wide_icon_is_centred_and_every_size_is_present() {
        // 4x2: left half opaque red, right half opaque blue.
        let mut px = Vec::new();
        for _y in 0..2 {
            for x in 0..4 {
                px.extend_from_slice(if x < 2 {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 0, 255, 255]
                });
            }
        }
        let img = IconImage::new(4, 2, px).unwrap();
        let icns = encode(&img).unwrap();
        assert_eq!(encode(&img).unwrap(), icns, "deterministic");
        let entries = parse(&icns).unwrap();
        assert_eq!(entries.len(), ENTRIES.len() + 1);
        for ((ty, data), (want_ty, size)) in entries
            .iter()
            .zip(ENTRIES.iter().copied().chain(std::iter::once(LARGEST)))
        {
            assert_eq!(ty, want_ty);
            let (w, h, rgba) = decode(data);
            assert_eq!((w, h), (size, size));
            let at = |x: u32, y: u32| -> [u8; 4] {
                let i = ((y * size + x) * 4) as usize;
                [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
            };
            // Padded to a square: the top and bottom quarters are transparent.
            assert_eq!(at(size / 2, 0)[3], 0);
            assert_eq!(at(size / 2, size - 1)[3], 0);
            // Colour survives premultiplication in the middle band.
            assert_eq!(at(size / 8, size / 2), [255, 0, 0, 255]);
            assert_eq!(at(size - 1 - size / 8, size / 2), [0, 0, 255, 255]);
        }
    }

    #[test]
    fn downscaling_averages_areas() {
        // 2x2 checkerboard of opaque white and transparent → 1 px is half-transparent white.
        let img = IconImage::new(
            2,
            2,
            vec![
                255, 255, 255, 255, 0, 0, 0, 0, //
                0, 0, 0, 0, 255, 255, 255, 255,
            ],
        )
        .unwrap();
        let (edge, src) = square_premultiplied(&img);
        let one = resample(edge, &src, 1);
        assert_eq!(one, vec![255, 255, 255, 128]);
    }

    #[test]
    fn the_placeholder_is_stable_per_slug() {
        let a = placeholder("fallout-shelter");
        let b = placeholder("fallout-shelter");
        let c = placeholder("xonotic");
        assert_eq!(a, b);
        assert_ne!(a.rgba, c.rgba);
        assert_eq!(a.pixel(0, 0).unwrap()[3], 0, "transparent corner");
        assert_eq!(a.pixel(128, 128).unwrap()[3], 255, "opaque centre");
        assert!(parse(&encode(&a).unwrap()).is_some());
    }

    #[test]
    fn malformed_files_are_rejected() {
        assert!(parse(b"icns").is_none());
        assert!(parse(b"nope\0\0\0\x08").is_none());
        assert!(parse(b"icns\0\0\0\x10ic07\0\0\0\x02").is_none());
    }
}
