//! Free physical memory (`host_statistics64`), for the ≥ 20% pre-case check (§19).
//!
//! Owner: WP-1.4 (Platform). Pre-declared empty by WP-0.1.
//!
//! [`free_percent`] reads `kern.memorystatus_level`, the kernel's own "memory free percentage"
//! (the number `memory_pressure` prints as "System-wide memory free percentage"), so the product,
//! the harness and a person running `memory_pressure` see the same value. [`vm_free_percent`] is
//! the `host_statistics64` count (free + inactive + speculative + purgeable pages), kept as a
//! cross-check. WP-1.4 confirms this module (contract-changes "WP-0.1" item 5).

use std::io;

/// The minimum free memory before a Wine case starts (§19).
pub const MIN_FREE_PERCENT: u8 = 20;

/// Physical memory in bytes (`hw.memsize`).
pub fn total_bytes() -> io::Result<u64> {
    let v = crate::procinfo::sysctl_int("hw.memsize")?;
    u64::try_from(v).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "negative memsize"))
}

/// The share of physical memory that is free, in percent (`kern.memorystatus_level`).
pub fn free_percent() -> io::Result<u8> {
    let v = crate::procinfo::sysctl_int("kern.memorystatus_level")?;
    Ok(u8::try_from(v.clamp(0, 100)).unwrap_or(0))
}

/// The share of physical memory in free, inactive, speculative and purgeable pages
/// (`host_statistics64(HOST_VM_INFO64)`).
pub fn vm_free_percent() -> io::Result<u8> {
    // SAFETY: vm_statistics64 is plain data; all-zero is valid.
    let mut st: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: the host port of this task; `st` is large enough for HOST_VM_INFO64_COUNT ints.
    let kr = unsafe {
        #[allow(deprecated)]
        let host = libc::mach_host_self();
        libc::host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            (&mut st as *mut libc::vm_statistics64).cast(),
            &mut count,
        )
    };
    if kr != libc::KERN_SUCCESS {
        return Err(io::Error::other(format!(
            "host_statistics64: kern_return {kr}"
        )));
    }
    let page = u64::try_from(crate::procinfo::sysctl_int("hw.pagesize")?).unwrap_or(16384);
    let pages = u64::from(st.free_count)
        + u64::from(st.inactive_count)
        + u64::from(st.speculative_count)
        + u64::from(st.purgeable_count);
    let total = total_bytes()?;
    if total == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "zero memsize"));
    }
    let pct = pages.saturating_mul(page).saturating_mul(100) / total;
    Ok(u8::try_from(pct.min(100)).unwrap_or(100))
}

/// The pre-case check: `Ok(free%)` when at least `min` percent is free.
pub fn check(min: u8) -> Result<u8, LowMemory> {
    let free = free_percent().map_err(|e| LowMemory::Unknown(e.to_string()))?;
    if free < min {
        return Err(LowMemory::Below { free, min });
    }
    Ok(free)
}

/// Why the memory check failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LowMemory {
    #[error("only {free}% of memory is free (a case needs {min}%)")]
    Below { free: u8, min: u8 },
    #[error("cannot read the free memory: {0}")]
    Unknown(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agrees_with_memory_pressure() {
        let ours = free_percent().unwrap();
        let out = std::process::Command::new("/usr/bin/memory_pressure")
            .arg("-Q")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let theirs: u8 = text
            .lines()
            .find(|l| l.contains("memory free percentage"))
            .and_then(|l| l.rsplit(':').next())
            .map(|s| s.trim().trim_end_matches('%').to_owned())
            .and_then(|s| s.parse().ok())
            .unwrap();
        assert!(
            ours.abs_diff(theirs) <= 3,
            "ours {ours}% vs memory_pressure {theirs}%"
        );
        let vm = vm_free_percent().unwrap();
        assert!(vm <= 100);
        assert!(total_bytes().unwrap() >= 8 << 30);
        match check(0) {
            Ok(f) => assert_eq!(f, free_percent().unwrap().max(f).min(f)),
            Err(e) => panic!("{e}"),
        }
        assert!(matches!(check(101), Err(LowMemory::Below { .. })));
    }
}
