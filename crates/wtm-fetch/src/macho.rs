//! The Mach-O architecture check of §8.1 step 6: "the Mach-O arch of the loader, wineserver and
//! key `.so` files matches `unix_arch`". Reads only the header (thin or fat, 32- or 64-bit).

use std::io::Read as _;
use std::path::Path;
use wtm_model::CpuArch;

const MH_MAGIC: u32 = 0xfeed_face;
const MH_MAGIC_64: u32 = 0xfeed_facf;
const FAT_MAGIC: u32 = 0xcafe_babe;
const FAT_MAGIC_64: u32 = 0xcafe_babf;

const CPU_TYPE_X86: u32 = 7;
const CPU_ARCH_ABI64: u32 = 0x0100_0000;
const CPU_TYPE_X86_64: u32 = CPU_TYPE_X86 | CPU_ARCH_ABI64;
const CPU_TYPE_ARM64: u32 = 12 | CPU_ARCH_ABI64;

fn cpu(cputype: u32) -> Option<CpuArch> {
    match cputype {
        CPU_TYPE_X86_64 => Some(CpuArch::X86_64),
        CPU_TYPE_ARM64 => Some(CpuArch::Arm64),
        CPU_TYPE_X86 => Some(CpuArch::X86),
        _ => None,
    }
}

/// The architectures in a Mach-O header; `None` if `head` is not Mach-O. A fat binary lists every
/// slice this code knows.
pub fn arches(head: &[u8]) -> Option<Vec<CpuArch>> {
    let u32_at = |off: usize, big: bool| -> Option<u32> {
        let b: [u8; 4] = head.get(off..off + 4)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    };
    let magic_le = u32_at(0, false)?;
    if magic_le == MH_MAGIC_64 || magic_le == MH_MAGIC {
        return Some(cpu(u32_at(4, false)?).into_iter().collect());
    }
    let magic_be = u32_at(0, true)?;
    let entry = match magic_be {
        FAT_MAGIC => 20,
        FAT_MAGIC_64 => 32,
        _ => return None,
    };
    let n = usize::try_from(u32_at(4, true)?).ok()?;
    // Java class files share 0xcafebabe; their "count" is a version number in the 40s+.
    if n == 0 || n > 16 {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..n {
        if let Some(a) = cpu(u32_at(8 + i * entry, true)?) {
            out.push(a);
        }
    }
    Some(out)
}

/// The architectures of the Mach-O file at `path` (`None` if it is not Mach-O).
pub fn file_arches(path: &Path) -> std::io::Result<Option<Vec<CpuArch>>> {
    let mut head = vec![0u8; 8 + 16 * 32];
    let mut f = std::fs::File::open(path)?;
    let mut n = 0;
    while n < head.len() {
        let r = f.read(&mut head[n..])?;
        if r == 0 {
            break;
        }
        n += r;
    }
    head.truncate(n);
    Ok(arches(&head))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thin_and_fat_headers() {
        let mut thin = MH_MAGIC_64.to_le_bytes().to_vec();
        thin.extend(CPU_TYPE_X86_64.to_le_bytes());
        assert_eq!(arches(&thin), Some(vec![CpuArch::X86_64]));
        let mut arm = MH_MAGIC_64.to_le_bytes().to_vec();
        arm.extend(CPU_TYPE_ARM64.to_le_bytes());
        assert_eq!(arches(&arm), Some(vec![CpuArch::Arm64]));
        let mut fat = FAT_MAGIC.to_be_bytes().to_vec();
        fat.extend(2u32.to_be_bytes());
        for t in [CPU_TYPE_X86_64, CPU_TYPE_ARM64] {
            fat.extend(t.to_be_bytes());
            fat.extend([0u8; 16]);
        }
        assert_eq!(arches(&fat), Some(vec![CpuArch::X86_64, CpuArch::Arm64]));
        assert_eq!(arches(b"MZ\x90\x00 a PE file"), None);
        assert_eq!(arches(b"\x7fELF"), None);
        let mut java = FAT_MAGIC.to_be_bytes().to_vec();
        java.extend(52u32.to_be_bytes());
        assert_eq!(arches(&java), None);
    }

    #[test]
    fn reads_a_real_binary() {
        // Every Mac has /bin/sh, a fat or arm64 binary.
        let a = file_arches(Path::new("/bin/sh")).unwrap().unwrap();
        assert!(
            a.contains(&CpuArch::Arm64) || a.contains(&CpuArch::X86_64),
            "{a:?}"
        );
        let t = tempfile::NamedTempFile::new().unwrap();
        assert_eq!(file_arches(t.path()).unwrap(), None);
    }
}
