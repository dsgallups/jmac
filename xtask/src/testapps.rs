//! `cargo xtask testapps [--clean] [--jobs N] [x64|x86|all|imports …]`: builds
//! `testapps/bin/*.exe` with mingw-w64 (ARCHITECTURE §3.1, MILESTONES WP-0.4).
//!
//! Owner: WP-0.4 (Quality) in M0; WP-1.7 (Quality) from M1.
//!
//! Runs `make -C testapps -j<N>` under a deadline, then checks that every program `make list`
//! names exists and is a PE image of the right machine (`<name>32.exe` is i386, everything else,
//! `hello64.exe` included, x86_64), and that `nowindow.exe`/`nowindow32.exe` import no USER32.dll
//! (their default run is the windowless control; `--hidden-window` loads user32.dll at run time),
//! read from the import table with the mingw objdump (`$OBJDUMP`, the Makefile's default otherwise).
//! Prints `testapps: built <n> programs in testapps/bin` and exits 0, or names what is wrong and
//! exits 1.

use crate::util;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

/// A full build takes ~20 s on the dev Mac; anything near this is a hang.
const MAKE_DEADLINE: Duration = Duration::from_secs(10 * 60);
const LIST_DEADLINE: Duration = Duration::from_secs(60);
/// The compilers the Makefile uses (`CC64`, `CC32`).
const COMPILERS: [&str; 2] = ["x86_64-w64-mingw32-gcc", "i686-w64-mingw32-gcc"];
/// The Makefile's `OBJDUMP` default (mingw-w64's; it reads both PE32 and PE32+).
const DEFAULT_OBJDUMP: &str = "x86_64-w64-mingw32-objdump";
const OBJDUMP_DEADLINE: Duration = Duration::from_secs(60);
/// The programs whose import table must not name USER32.dll (wave-4 `nowindow-user32-check`).
const NO_USER32: [&str; 2] = ["nowindow", "nowindow32"];

#[derive(clap::Args, Debug)]
pub struct Args {
    /// `--clean` (remove testapps/bin first), `--jobs N`, then make targets (`x64`, `x86`, `all`,
    /// `imports`); no target builds everything
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "ARGS"
    )]
    pub args: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Opts {
    clean: bool,
    jobs: Option<u32>,
    targets: Vec<String>,
}

fn parse(args: &[String]) -> Result<Opts> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--clean" => o.clean = true,
            "--jobs" | "-j" => {
                let n = it.next().context("--jobs needs a number")?;
                o.jobs = Some(n.parse().with_context(|| format!("--jobs {n}"))?);
            }
            "x64" | "x86" | "all" | "imports" => o.targets.push(a.clone()),
            other => bail!(
                "unknown argument {other:?} (expected --clean, --jobs N, x64, x86, all, imports)"
            ),
        }
    }
    Ok(o)
}

pub fn run(args: Args) -> Result<ExitCode> {
    let opts = parse(&args.args)?;
    let dir = util::repo_root().join("testapps");
    if !dir.join("Makefile").is_file() {
        bail!("{} has no Makefile", dir.display());
    }
    for cc in COMPILERS {
        if which(cc).is_none() {
            bail!(
                "{cc} not found on PATH; install mingw-w64 (`brew install mingw-w64 vulkan-headers`)"
            );
        }
    }
    let objdump = objdump();
    if !objdump.contains('/') && which(&objdump).is_none() {
        bail!(
            "{objdump} not found on PATH; install mingw-w64 (`brew install mingw-w64 vulkan-headers`)"
        );
    }
    if opts.clean {
        let bin = dir.join("bin");
        if bin.exists() {
            std::fs::remove_dir_all(&bin).with_context(|| format!("remove {}", bin.display()))?;
        }
    }
    let jobs = opts
        .jobs
        .or_else(|| std::env::var("CARGO_BUILD_JOBS").ok()?.parse().ok())
        .unwrap_or(6)
        .max(1);
    let mut make = Command::new("make");
    make.arg("-C").arg(&dir).arg(format!("-j{jobs}"));
    make.args(&opts.targets);
    let status = util::run_inherit(&mut make, MAKE_DEADLINE)?;
    if !status.success() {
        bail!("`{}` failed ({status})", util::describe(&make));
    }

    let wanted = expected_programs(&dir, &opts.targets)?;
    if wanted.is_empty() {
        bail!("`make list` named no programs");
    }
    let mut problems = Vec::new();
    for rel in &wanted {
        let path = dir.join(rel);
        let want = expected_machine(rel);
        match pe_machine(&path) {
            Ok(m) if m == want => {}
            Ok(m) => problems.push(format!(
                "{}: PE machine {m:#06x}, want {want:#06x}",
                path.display()
            )),
            Err(e) => problems.push(format!("{}: {e:#}", path.display())),
        }
        if must_not_import_user32(rel)
            && let Err(e) = check_no_user32(&objdump, &path)
        {
            problems.push(format!("{}: {e:#}", path.display()));
        }
    }
    if !problems.is_empty() {
        for p in &problems {
            eprintln!("testapps: {p}");
        }
        return Ok(ExitCode::FAILURE);
    }
    println!("testapps: built {} programs in testapps/bin", wanted.len());
    Ok(ExitCode::SUCCESS)
}

/// The programs a build of `targets` produces, from `make list` (`bin/<name>.exe` paths).
fn expected_programs(dir: &Path, targets: &[String]) -> Result<Vec<PathBuf>> {
    let out = util::run_capture(
        Command::new("make")
            .arg("-s")
            .arg("-C")
            .arg(dir)
            .arg("list"),
        LIST_DEADLINE,
    )?;
    if !out.status.success() {
        bail!("make list failed: {}", out.stderr.trim());
    }
    let has = |t: &str| targets.iter().any(|x| x == t);
    let only_x64 = has("x64") && !has("x86") && !has("all");
    let only_x86 = has("x86") && !has("x64") && !has("all");
    Ok(out
        .stdout
        .split_whitespace()
        .filter(|p| p.ends_with(".exe"))
        .map(PathBuf::from)
        .filter(|p| {
            let x86 = expected_machine(p) == MACHINE_I386;
            !(only_x64 && x86 || only_x86 && !x86)
        })
        .collect())
}

const MACHINE_AMD64: u16 = 0x8664;
const MACHINE_I386: u16 = 0x014c;

/// `<name>32.exe` is i386, everything else (including `hello64.exe`) is x86_64.
fn expected_machine(p: &Path) -> u16 {
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    if stem.ends_with("32") {
        MACHINE_I386
    } else {
        MACHINE_AMD64
    }
}

/// Reads the COFF `Machine` field: `MZ` header, `e_lfanew` at 0x3c, `PE\0\0`, then the machine.
fn pe_machine(path: &Path) -> Result<u16> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    pe_machine_of(&bytes)
}

fn pe_machine_of(bytes: &[u8]) -> Result<u16> {
    if bytes.len() < 0x40 || &bytes[..2] != b"MZ" {
        bail!("not a PE image (no MZ header)");
    }
    let lfanew = u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]) as usize;
    let sig = bytes
        .get(lfanew..lfanew + 6)
        .context("truncated PE header")?;
    if &sig[..4] != b"PE\0\0" {
        bail!("not a PE image (no PE signature at {lfanew:#x})");
    }
    Ok(u16::from_le_bytes([sig[4], sig[5]]))
}

/// Whether `rel` is one of [`NO_USER32`].
fn must_not_import_user32(rel: &Path) -> bool {
    rel.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| NO_USER32.contains(&s))
}

/// The objdump the Makefile uses: `$OBJDUMP`, else [`DEFAULT_OBJDUMP`].
fn objdump() -> String {
    std::env::var("OBJDUMP")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_OBJDUMP.to_string())
}

/// The DLL names in `objdump -p` output (its `\tDLL Name: KERNEL32.dll` lines).
fn dll_imports(objdump_p: &str) -> Vec<String> {
    objdump_p
        .lines()
        .filter_map(|l| l.trim().strip_prefix("DLL Name:"))
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
        .collect()
}

/// Fails when `objdump -p` of `path` lists USER32.dll among its imports, or lists no import at all
/// (then the table could not be read and nothing was checked).
fn check_no_user32(objdump: &str, path: &Path) -> Result<()> {
    let out = util::run_capture(Command::new(objdump).arg("-p").arg(path), OBJDUMP_DEADLINE)?;
    if !out.status.success() {
        bail!(
            "`{objdump} -p` failed ({}): {}",
            out.status,
            out.stderr.trim()
        );
    }
    let dlls = dll_imports(&out.stdout);
    if dlls.is_empty() {
        bail!("`{objdump} -p` listed no imported DLL, so its USER32.dll import was not checked");
    }
    if dlls.iter().any(|d| d.eq_ignore_ascii_case("user32.dll")) {
        bail!(
            "imports USER32.dll ({}); its default run must stay windowless (no -luser32: \
             --hidden-window loads user32.dll at run time)",
            dlls.join(" ")
        );
    }
    Ok(())
}

fn which(prog: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(prog))
            .find(|p| p.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn testapps_parses_flags_and_targets() {
        assert_eq!(parse(&args(&[])).unwrap(), Opts::default());
        let o = parse(&args(&["--clean", "--jobs", "3", "x64"])).unwrap();
        assert!(o.clean);
        assert_eq!(o.jobs, Some(3));
        assert_eq!(o.targets, ["x64"]);
        assert!(parse(&args(&["--bogus"])).is_err());
        assert!(parse(&args(&["--jobs"])).is_err());
    }

    #[test]
    fn testapps_machine_from_name() {
        assert_eq!(
            expected_machine(Path::new("bin/hello64.exe")),
            MACHINE_AMD64
        );
        assert_eq!(expected_machine(Path::new("bin/hello32.exe")), MACHINE_I386);
        assert_eq!(
            expected_machine(Path::new("bin/crashtest32.exe")),
            MACHINE_I386
        );
        assert_eq!(
            expected_machine(Path::new("bin/nowindow.exe")),
            MACHINE_AMD64
        );
    }

    #[test]
    fn testapps_reads_the_coff_machine() {
        let mut img = vec![0u8; 0x90];
        img[..2].copy_from_slice(b"MZ");
        img[0x3c] = 0x80;
        img[0x80..0x84].copy_from_slice(b"PE\0\0");
        img[0x84..0x86].copy_from_slice(&MACHINE_I386.to_le_bytes());
        assert_eq!(pe_machine_of(&img).unwrap(), MACHINE_I386);
        assert!(pe_machine_of(b"ELF").is_err());
        img[0x80] = b'X';
        assert!(pe_machine_of(&img).is_err());
    }

    #[test]
    fn testapps_reads_dll_imports_from_objdump() {
        let out = "The Import Tables (interpreted .idata section contents)\n\
                   \tDLL Name: KERNEL32.dll\n\
                   \tvma:  Hint/Ord Member-Name Bound-To\n\
                   \tDLL Name: user32.dll\n";
        assert_eq!(dll_imports(out), ["KERNEL32.dll", "user32.dll"]);
        assert!(dll_imports("no imports here").is_empty());
        assert!(must_not_import_user32(Path::new("bin/nowindow.exe")));
        assert!(must_not_import_user32(Path::new("bin/nowindow32.exe")));
        assert!(!must_not_import_user32(Path::new("bin/d3d9tri.exe")));
        assert!(!must_not_import_user32(Path::new("bin/hello64.exe")));
    }

    /// The check on the real programs: nowindow.exe passes, d3d9tri.exe (linked with -luser32)
    /// fails. Needs `cargo xtask testapps` and the mingw objdump; says so and skips otherwise.
    #[test]
    fn testapps_user32_check_on_the_built_programs() {
        let bin = util::repo_root().join("testapps/bin");
        let objdump = objdump();
        let (clean, user32) = (bin.join("nowindow.exe"), bin.join("d3d9tri.exe"));
        if !clean.is_file() || !user32.is_file() || which(&objdump).is_none() {
            eprintln!("skipped: testapps/bin not built or {objdump} missing");
            return;
        }
        check_no_user32(&objdump, &clean).unwrap();
        let nowindow32 = bin.join("nowindow32.exe");
        if nowindow32.is_file() {
            check_no_user32(&objdump, &nowindow32).unwrap();
        }
        let e = check_no_user32(&objdump, &user32).unwrap_err();
        assert!(format!("{e:#}").contains("imports USER32.dll"), "{e:#}");
        let not_pe = bin.join("../Makefile");
        assert!(check_no_user32(&objdump, &not_pe).is_err());
    }
}
