//! Wine's builtin stamp: `Wine builtin DLL\0` right after the 64-byte DOS header (offset 0x40).
//! Wine loads a PE found through `WINEDLLPATH*` as a builtin only when it carries the stamp; a
//! native DLL in `system32` must not carry it, or `wineboot -u` rewrites it (CCR-0R.3-2)
//! [M S01 Q4].

/// The stamp Wine compares (`builtin_signature`, 17 bytes with its NUL).
pub const BUILTIN_STAMP_BYTES: &[u8; 17] = b"Wine builtin DLL\0";
/// Where it sits: `sizeof(IMAGE_DOS_HEADER)`.
pub const STAMP_OFFSET: usize = 0x40;
/// How many bytes the stamp transform writes: the stamp, then zeros up to 0x60, exactly what
/// Gcenx's `repack-builtin` archive carries (the 20230507 and repack-builtin DLLs differ only in
/// bytes 0x40–0x5f, measured 2026-11-02).
pub const STAMP_SPAN: usize = 0x20;

/// Why a file cannot be stamped.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StampError {
    #[error("not a PE image (no MZ header)")]
    NotPe,
    #[error("the PE header starts at {e_lfanew:#x}, inside the stamp's span (0x40..0x60)")]
    HeaderInSpan { e_lfanew: u32 },
}

/// Whether `bytes` carry Wine's builtin stamp.
pub fn is_builtin_stamped(bytes: &[u8]) -> bool {
    bytes.get(STAMP_OFFSET..STAMP_OFFSET + BUILTIN_STAMP_BYTES.len())
        == Some(&BUILTIN_STAMP_BYTES[..])
}

/// Writes the stamp in place: `Wine builtin DLL\0` padded with zeros to 0x60. Only the DOS stub is
/// touched, so the image stays byte-identical from 0x60 on.
pub fn stamp_in_place(bytes: &mut [u8]) -> Result<(), StampError> {
    if bytes.len() < 0x60 || &bytes[..2] != b"MZ" {
        return Err(StampError::NotPe);
    }
    let e_lfanew = u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]);
    if (e_lfanew as usize) < STAMP_OFFSET + STAMP_SPAN {
        return Err(StampError::HeaderInSpan { e_lfanew });
    }
    let span = &mut bytes[STAMP_OFFSET..STAMP_OFFSET + STAMP_SPAN];
    span.fill(0);
    span[..BUILTIN_STAMP_BYTES.len()].copy_from_slice(BUILTIN_STAMP_BYTES);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_pe(e_lfanew: u32) -> Vec<u8> {
        let mut b = vec![0xccu8; 0x100];
        b[..2].copy_from_slice(b"MZ");
        b[0x3c..0x40].copy_from_slice(&e_lfanew.to_le_bytes());
        b
    }

    #[test]
    fn stamps_only_the_dos_stub() {
        let orig = fake_pe(0x80);
        let mut b = orig.clone();
        assert!(!is_builtin_stamped(&b));
        stamp_in_place(&mut b).unwrap();
        assert!(is_builtin_stamped(&b));
        assert_eq!(&b[..0x40], &orig[..0x40]);
        assert_eq!(&b[0x40..0x50], b"Wine builtin DLL");
        assert!(b[0x50..0x60].iter().all(|&x| x == 0));
        assert_eq!(&b[0x60..], &orig[0x60..]);
        // Idempotent.
        let again = {
            let mut c = b.clone();
            stamp_in_place(&mut c).unwrap();
            c
        };
        assert_eq!(again, b);
    }

    #[test]
    fn refuses_what_it_cannot_stamp() {
        assert_eq!(stamp_in_place(&mut [0u8; 0x80]), Err(StampError::NotPe));
        assert_eq!(
            stamp_in_place(&mut fake_pe(0x50)),
            Err(StampError::HeaderInSpan { e_lfanew: 0x50 })
        );
        assert!(!is_builtin_stamped(b"MZ"));
    }
}
