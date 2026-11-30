//! `IconImage`: the decoded game icon that flows `wtm-pe` → core → `wtm-shim` / `wtm-export`
//! (ARCHITECTURE §3.2, §15.3). In-process only: never serialised (a 1024² icon is 4 MiB of RGBA).

use std::fmt;

/// Straight (non-premultiplied) RGBA8, row-major, top row first.
#[derive(Clone, PartialEq, Eq)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// An icon whose buffer does not match its size.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IconError {
    #[error("icon has a zero dimension ({width}x{height})")]
    Empty { width: u32, height: u32 },
    #[error("icon is larger than 1024x1024 ({width}x{height})")]
    TooLarge { width: u32, height: u32 },
    #[error("icon buffer has {actual} bytes, {width}x{height} RGBA needs {expected}")]
    BadLength {
        width: u32,
        height: u32,
        expected: usize,
        actual: usize,
    },
}

impl IconImage {
    /// The largest edge the pipeline accepts (the `.icns` master is 1024²).
    pub const MAX_EDGE: u32 = 1024;

    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<IconImage, IconError> {
        if width == 0 || height == 0 {
            return Err(IconError::Empty { width, height });
        }
        if width > Self::MAX_EDGE || height > Self::MAX_EDGE {
            return Err(IconError::TooLarge { width, height });
        }
        // Both edges ≤ 1024, so this cannot overflow.
        let expected = width as usize * height as usize * 4;
        if rgba.len() != expected {
            return Err(IconError::BadLength {
                width,
                height,
                expected,
                actual: rgba.len(),
            });
        }
        Ok(IconImage {
            width,
            height,
            rgba,
        })
    }

    /// The RGBA bytes of pixel (x, y), if inside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let p = self.rgba.get(i..i + 4)?;
        Some([p[0], p[1], p[2], p[3]])
    }
}

impl fmt::Debug for IconImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "IconImage({}x{}, {} bytes)",
            self.width,
            self.height,
            self.rgba.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_size() {
        let ok = IconImage::new(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert_eq!(ok.pixel(1, 0), Some([5, 6, 7, 8]));
        assert_eq!(ok.pixel(2, 0), None);
        assert!(matches!(
            IconImage::new(2, 2, vec![0; 15]),
            Err(IconError::BadLength { .. })
        ));
        assert!(matches!(
            IconImage::new(0, 2, vec![]),
            Err(IconError::Empty { .. })
        ));
        assert!(matches!(
            IconImage::new(2048, 1, vec![]),
            Err(IconError::TooLarge { .. })
        ));
        assert_eq!(format!("{ok:?}"), "IconImage(2x1, 8 bytes)");
    }
}
