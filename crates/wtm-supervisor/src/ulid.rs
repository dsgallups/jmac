//! Session ids: ULIDs (48-bit millisecond timestamp, 80 random bits, Crockford base32),
//! monotonic within this process.

use std::io::Read as _;
use std::sync::Mutex;
use wtm_model::SessionId;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn random80() -> u128 {
    let mut b = [0u8; 10];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .is_ok();
    if !ok {
        // Fallback: time and pid mixed through the std hasher (never fails).
        use std::hash::{BuildHasher as _, Hasher as _};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(crate::os::now_micros().into());
        h.write_u32(std::process::id());
        let x = h.finish();
        b[..8].copy_from_slice(&x.to_le_bytes());
    }
    b.iter().fold(0u128, |acc, x| (acc << 8) | u128::from(*x))
}

/// Encodes 128 bits as 26 Crockford base32 characters (the first encodes the top 3 bits).
pub fn encode(value: u128) -> String {
    (0..26)
        .map(|i| {
            let shift = 125 - 5 * i;
            char::from(ALPHABET[usize::try_from((value >> shift) & 31).unwrap_or(0)])
        })
        .collect()
}

static LAST: Mutex<(u64, u128)> = Mutex::new((0, 0));

/// A new session id.
pub fn new_session_id() -> SessionId {
    let ms = crate::os::now_micros() / 1000;
    let value = {
        let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
        let rand = if ms <= last.0 {
            // Same (or an earlier) millisecond: keep the ULID monotonic.
            (last.1 + 1) & ((1u128 << 80) - 1)
        } else {
            random80()
        };
        let ms = ms.max(last.0);
        *last = (ms, rand);
        (u128::from(ms & ((1u64 << 48) - 1)) << 80) | rand
    };
    // 26 Crockford characters with a first character ≤ 7 always validate.
    match SessionId::new(encode(value)) {
        Ok(id) => id,
        Err(e) => unreachable!("a generated ULID is valid: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_valid_unique_and_sorted() {
        let ids: Vec<SessionId> = (0..200).map(|_| new_session_id()).collect();
        for w in ids.windows(2) {
            assert!(w[0].as_str() < w[1].as_str(), "{} !< {}", w[0], w[1]);
        }
        assert_eq!(encode(0), "00000000000000000000000000");
        assert_eq!(encode(u128::MAX), "7ZZZZZZZZZZZZZZZZZZZZZZZZZ");
    }
}
