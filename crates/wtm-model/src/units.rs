//! Units that cross IPC as plain numbers, and the macOS version type (ARCHITECTURE §3.3, §4).
//!
//! IPC rule: no `u64`/`i64`/`usize` without `specta_typescript::Number`, no `f64`. `Bytes`,
//! `Millis` and `Count` are the only 64-bit integers that cross IPC; they are exact below 2^53
//! (8 PiB, 285 000 years), which every real value is.
//!
//! specta reads `#[serde(transparent)]` as its own `transparent`, which cannot be combined with a
//! type override; hence `specta(transparent = false, type = specta_typescript::Number)`.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

/// A byte count. Serialises as a bare number.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
#[cfg_attr(
    feature = "specta",
    derive(specta::Type),
    specta(transparent = false, type = specta_typescript::Number)
)]
pub struct Bytes(pub u64);

impl Bytes {
    pub const ZERO: Bytes = Bytes(0);
    pub const KIB: u64 = 1024;
    pub const MIB: u64 = 1024 * 1024;
    pub const GIB: u64 = 1024 * 1024 * 1024;

    pub const fn from_mib(mib: u64) -> Bytes {
        Bytes(mib.saturating_mul(Self::MIB))
    }

    pub const fn from_gib(gib: u64) -> Bytes {
        Bytes(gib.saturating_mul(Self::GIB))
    }

    pub const fn saturating_add(self, other: Bytes) -> Bytes {
        Bytes(self.0.saturating_add(other.0))
    }

    pub const fn saturating_sub(self, other: Bytes) -> Bytes {
        Bytes(self.0.saturating_sub(other.0))
    }
}

impl fmt::Display for Bytes {
    /// Binary units with one decimal, for logs and CLI text (`1.5 GiB`). Machine-readable output
    /// prints the raw number instead.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const UNITS: [(&str, u64); 4] = [
            ("TiB", 1024 * 1024 * 1024 * 1024),
            ("GiB", Bytes::GIB),
            ("MiB", Bytes::MIB),
            ("KiB", Bytes::KIB),
        ];
        for (unit, size) in UNITS {
            if self.0 >= size {
                let tenths = self.0.saturating_mul(10) / size;
                return write!(f, "{}.{} {unit}", tenths / 10, tenths % 10);
            }
        }
        write!(f, "{} B", self.0)
    }
}

/// A duration in milliseconds. Serialises as a bare number.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
#[cfg_attr(
    feature = "specta",
    derive(specta::Type),
    specta(transparent = false, type = specta_typescript::Number)
)]
pub struct Millis(pub u64);

impl Millis {
    pub const ZERO: Millis = Millis(0);

    pub const fn from_secs(secs: u64) -> Millis {
        Millis(secs.saturating_mul(1000))
    }

    pub const fn as_duration(self) -> Duration {
        Duration::from_millis(self.0)
    }
}

impl From<Duration> for Millis {
    /// Saturates at `u64::MAX` ms.
    fn from(d: Duration) -> Millis {
        Millis(u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }
}

impl From<Millis> for Duration {
    fn from(m: Millis) -> Duration {
        m.as_duration()
    }
}

impl fmt::Display for Millis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ms", self.0)
    }
}

/// A count of things (files, chunks, items) for progress reporting. Serialises as a bare number.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
#[cfg_attr(
    feature = "specta",
    derive(specta::Type),
    specta(transparent = false, type = specta_typescript::Number)
)]
pub struct Count(pub u64);

/// A macOS version such as `15.0` or `26.6.1`, ordered numerically. Serialises as the dotted
/// string (`min_macos = "15.0"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "specta", derive(specta::Type), specta(type = String))]
pub struct MacVersion {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
}

impl MacVersion {
    /// The product floor (ARCHITECTURE §0): every binary targets macOS 15.0.
    pub const FLOOR: MacVersion = MacVersion::new(15, 0, 0);

    pub const fn new(major: u16, minor: u16, patch: u16) -> MacVersion {
        MacVersion {
            major,
            minor,
            patch,
        }
    }
}

/// A malformed macOS version string.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid macOS version {0:?}: expected MAJOR[.MINOR[.PATCH]]")]
pub struct MacVersionError(pub String);

impl FromStr for MacVersion {
    type Err = MacVersionError;

    fn from_str(s: &str) -> Result<MacVersion, MacVersionError> {
        let err = || MacVersionError(s.to_owned());
        let mut parts = s.split('.');
        let mut next = |required: bool| -> Result<u16, MacVersionError> {
            match parts.next() {
                Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
                    p.parse().map_err(|_| err())
                }
                None if !required => Ok(0),
                _ => Err(err()),
            }
        };
        let v = MacVersion::new(next(true)?, next(false)?, next(false)?);
        if parts.next().is_some() {
            return Err(err());
        }
        Ok(v)
    }
}

impl fmt::Display for MacVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.patch == 0 {
            write!(f, "{}.{}", self.major, self.minor)
        } else {
            write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
        }
    }
}

impl Serialize for MacVersion {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for MacVersion {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<MacVersion, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_version_parses_and_orders() {
        let v: MacVersion = "26.6.1".parse().unwrap();
        assert_eq!(v, MacVersion::new(26, 6, 1));
        assert_eq!("15".parse::<MacVersion>().unwrap(), MacVersion::FLOOR);
        assert!("15.0".parse::<MacVersion>().unwrap() < "26.0".parse().unwrap());
        assert!("15.10".parse::<MacVersion>().unwrap() > "15.9".parse().unwrap());
        for bad in ["", "15.", ".1", "15.0.0.1", "15.x", "-1", "15 .0"] {
            assert!(bad.parse::<MacVersion>().is_err(), "{bad:?}");
        }
        assert_eq!(MacVersion::new(26, 0, 0).to_string(), "26.0");
        assert_eq!(MacVersion::new(26, 6, 1).to_string(), "26.6.1");
    }

    #[test]
    fn units_convert_and_print() {
        assert_eq!(Millis::from_secs(60).as_duration(), Duration::from_secs(60));
        assert_eq!(Millis::from(Duration::from_millis(1500)), Millis(1500));
        assert_eq!(Millis::from(Duration::MAX), Millis(u64::MAX));
        assert_eq!(Bytes::from_gib(5).0, 5 * 1024 * 1024 * 1024);
        assert_eq!(Bytes(167_322_744).to_string(), "159.5 MiB");
        assert_eq!(Bytes(512).to_string(), "512 B");
        assert_eq!(Bytes(10).saturating_sub(Bytes(20)), Bytes::ZERO);
    }
}
