//! The sign-in QR code as SVG, rendered in Rust (§12.2 step 2; `SteamEvent::QrChallenge.svg`).
//!
//! The SVG has a fixed, simple shape so that the CLI can draw the same code in a terminal
//! (`wintomac steam signin`) without a second QR encoder:
//!
//! ```text
//! <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 N N" shape-rendering="crispEdges"
//!  data-wintomac-qr="1"><rect width="N" height="N" fill="#fff"/><path fill="#000" d="M{x} {y}h1v1h-1z…"/></svg>
//! ```
//!
//! `N` is the module count plus a 4-module quiet zone on each side; each dark module is one
//! `M{x} {y}h1v1h-1z` in those units. Changing this shape means changing
//! `crates/wintomac-cli/src/cmd/steam.rs` (`qr_text`) in the same commit.

use qrcode::{Color, EcLevel, QrCode};
use wtm_model::CoreError;

/// The quiet zone, in modules (ISO/IEC 18004 asks for 4).
pub const QUIET: usize = 4;

/// Renders `url` as the SVG described in the module docs (error correction M).
pub fn svg(url: &str) -> Result<String, CoreError> {
    let code = QrCode::with_error_correction_level(url.as_bytes(), EcLevel::M).map_err(|e| {
        CoreError::internal("cannot render the sign-in QR code").with_detail(e.to_string())
    })?;
    let w = code.width();
    let n = w + 2 * QUIET;
    let colors = code.to_colors();
    let mut d = String::new();
    for (i, c) in colors.iter().enumerate() {
        if *c == Color::Dark {
            let (x, y) = (i % w + QUIET, i / w + QUIET);
            d.push_str(&format!("M{x} {y}h1v1h-1z"));
        }
    }
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {n} {n}\" shape-rendering=\"crispEdges\" data-wintomac-qr=\"1\"><rect width=\"{n}\" height=\"{n}\" fill=\"#fff\"/><path fill=\"#000\" d=\"{d}\"/></svg>"
    ))
}

/// The dark modules of an SVG made by [`svg`], as rows of booleans (quiet zone included).
pub fn modules(svg: &str) -> Option<Vec<Vec<bool>>> {
    let vb = svg.split("viewBox=\"0 0 ").nth(1)?;
    let n: usize = vb.split(' ').next()?.parse().ok()?;
    if n == 0 || n > 400 {
        return None;
    }
    let d = svg.split(" d=\"").nth(1)?.split('"').next()?;
    let mut grid = vec![vec![false; n]; n];
    for cell in d.split('M').filter(|c| !c.is_empty()) {
        let xy = cell.strip_suffix("h1v1h-1z")?;
        let (x, y) = xy.split_once(' ')?;
        let (x, y): (usize, usize) = (x.parse().ok()?, y.parse().ok()?);
        *grid.get_mut(y)?.get_mut(x)? = true;
    }
    Some(grid)
}
