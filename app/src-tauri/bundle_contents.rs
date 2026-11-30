//! What a release bundle's `Contents/Resources` must hold besides the frontend: the complete
//! canary set (`testapps/bin/*.exe` and the media clips, G25) and the third-party notices (G29).
//! A module of `build.rs`, and std-only: `xtask/src/release.rs` compiles it as well, so
//! `cargo xtask release --bundle-resources` (which `scripts/build-sidecars.mjs` runs) fills
//! `resources/` from the same list a release build of the app then checks, and `cargo nextest
//! run -p xtask` runs the tests below.
//!
//! The canary set is read from `testapps/Makefile`, the list `cargo xtask testapps` builds. Its
//! `X64` and `X86` lists leave out `vktri`/`vktri32` without the Vulkan headers and `nethello`
//! without Mono's `mcs` (`$(if $(HAVE_VK),vktri,)`); here every `$(if …)` counts as present, so a
//! machine without those tools cannot cut a bundle that would disable winevulkan and MoltenVK for
//! every user (a missing canary fails, and a failed canary disables its renderer).

use std::fs;
use std::io::Read as _;
use std::path::Path;

/// Where the canary programs are copied for a bundle, relative to `app/src-tauri`.
pub const TESTAPPS: &str = "resources/testapps";

/// The folders of [`TESTAPPS`] a bundle ships: `bundle.resources` in tauri.conf.json maps each
/// `resources/testapps/<dir>/` to `Contents/Resources/testapps/<dir>/`, and nothing else of
/// [`TESTAPPS`], so no file a build or a developer leaves beside them can reach a bundle (G39).
pub const TESTAPPS_DIRS: [&str; 2] = ["bin", "media"];

/// The notices file, relative to `app/src-tauri` (`Contents/Resources/THIRD-PARTY-NOTICES.txt`).
pub const NOTICES: &str = "resources/THIRD-PARTY-NOTICES.txt";

/// First line of the placeholder notices a debug build writes; release builds refuse it.
pub const NOTICES_PLACEHOLDER: &str = "jmac third-party notices: placeholder";

/// The placeholder's first line before the rename to jmac (WP-4.5.10): a tree a debug build
/// filled before it may still hold one, and it is no more real than the new one.
const OLD_NOTICES_PLACEHOLDER: &str = "wintomac third-party notices: placeholder";

/// The licence of the media clips, shipped beside them (`testapps/media/COPYING`).
const MEDIA_LICENCE: &str = "COPYING";

/// The files a bundle's `testapps` directory must hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Canaries {
    /// `bin/<name>.exe`, every program of the Makefile's `X64` and `X86` lists.
    pub exes: Vec<String>,
    /// `media/<file>`: the clips of the Makefile's `MEDIA` list and their licence.
    pub media: Vec<String>,
}

/// The canary set of `makefile` (the text of `testapps/Makefile`).
pub fn canaries(makefile: &str) -> Result<Canaries, String> {
    let mut exes = Vec::new();
    for list in ["X64", "X86"] {
        let names = words(makefile, list)?;
        if names.is_empty() {
            return Err(format!("testapps/Makefile: `{list} :=` names no program"));
        }
        for n in names {
            if !n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return Err(format!(
                    "testapps/Makefile: `{list}` holds {n:?}, which is not a program name"
                ));
            }
            exes.push(format!("{n}.exe"));
        }
    }
    let mut media = Vec::new();
    for w in words(makefile, "MEDIA")? {
        let Some(file) = w.strip_prefix("$(BIN)/") else {
            return Err(format!(
                "testapps/Makefile: `MEDIA` holds {w:?}, not a `$(BIN)/<clip>` path"
            ));
        };
        media.push(file.to_owned());
    }
    if media.is_empty() {
        return Err("testapps/Makefile: `MEDIA :=` names no clip".into());
    }
    media.push(MEDIA_LICENCE.to_owned());
    exes.sort();
    exes.dedup();
    Ok(Canaries { exes, media })
}

/// What of `set` is not in `dir` (a `testapps` directory: `bin/` and `media/`), as relative paths.
pub fn missing(dir: &Path, set: &Canaries) -> Vec<String> {
    let bin = set.exes.iter().map(|e| format!("bin/{e}"));
    let media = set.media.iter().map(|m| format!("media/{m}"));
    bin.chain(media)
        .filter(|rel| !dir.join(rel).is_file())
        .collect()
}

/// Whether `path` is missing, empty, or the placeholder a debug build writes.
pub fn notices_missing(path: &Path) -> bool {
    let Ok(f) = fs::File::open(path) else {
        return true;
    };
    let mut head = Vec::new();
    let longest = NOTICES_PLACEHOLDER.len().max(OLD_NOTICES_PLACEHOLDER.len());
    match f.take(longest as u64).read_to_end(&mut head) {
        Ok(0) | Err(_) => true,
        Ok(_) => [NOTICES_PLACEHOLDER, OLD_NOTICES_PLACEHOLDER]
            .iter()
            .any(|p| head.starts_with(p.as_bytes())),
    }
}

/// The words of `NAME := …` (continuation lines joined), with each `$(if <cond>,<word>,)` taken
/// as `<word>`: the full build makes it.
fn words(makefile: &str, name: &str) -> Result<Vec<String>, String> {
    let mut value: Option<String> = None;
    let mut lines = makefile.lines();
    while let Some(line) = lines.next() {
        let Some(rest) = line
            .strip_prefix(name)
            .and_then(|r| r.trim_start().strip_prefix(":="))
        else {
            continue;
        };
        if value.is_some() {
            return Err(format!("testapps/Makefile: `{name} :=` is set twice"));
        }
        let mut v = String::new();
        let mut cur = rest;
        loop {
            match cur.strip_suffix('\\') {
                Some(head) => {
                    v.push_str(head);
                    v.push(' ');
                    cur = lines.next().unwrap_or("");
                }
                None => {
                    v.push_str(cur);
                    break;
                }
            }
        }
        value = Some(v);
    }
    let value = value.ok_or_else(|| format!("testapps/Makefile has no `{name} :=` line"))?;
    Ok(expand_ifs(&value)?
        .split_whitespace()
        .map(str::to_owned)
        .collect())
}

/// `$(if <cond>,<then>,<else>)` → `<then>`; other text is kept.
fn expand_ifs(s: &str) -> Result<String, String> {
    const IF: &str = "$(if ";
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find(IF) {
        out.push_str(&rest[..at]);
        let body = &rest[at + IF.len()..];
        // Split the body on its top-level commas, up to its closing parenthesis.
        let (mut depth, mut parts, mut start, mut end) = (0usize, Vec::new(), 0usize, None);
        for (i, c) in body.char_indices() {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    parts.push(&body[start..i]);
                    end = Some(i);
                    break;
                }
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(&body[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        let end = end.ok_or_else(|| format!("testapps/Makefile: unclosed `$(if` in {s:?}"))?;
        let then = parts
            .get(1)
            .ok_or_else(|| format!("testapps/Makefile: `$(if` without a value in {s:?}"))?;
        out.push(' ');
        out.push_str(then.trim());
        out.push(' ');
        rest = &body[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAKEFILE: &str = "\
CC64    ?= x86_64-w64-mingw32-gcc
HAVE_VK := $(if $(wildcard $(VULKAN_INC)/vulkan/vulkan.h),1,)
X64 := hello64 d3d11tri \\
       drmexit $(if $(HAVE_VK),vktri,) $(if $(HAVE_MCS),nethello,)
X86 := hello32 d3d9tri32 $(if $(HAVE_VK),vktri32,)
MEDIA := $(BIN)/clip.mp4 $(BIN)/clip.wmv
x64: $(X64:%=$(BIN)/%.exe) $(MEDIA)
";

    #[test]
    fn bundle_contents_reads_every_program_of_a_full_build() {
        let c = canaries(MAKEFILE).unwrap();
        assert_eq!(
            c.exes,
            [
                "d3d11tri.exe",
                "d3d9tri32.exe",
                "drmexit.exe",
                "hello32.exe",
                "hello64.exe",
                "nethello.exe",
                "vktri.exe",
                "vktri32.exe",
            ]
        );
        assert_eq!(c.media, ["clip.mp4", "clip.wmv", "COPYING"]);
    }

    #[test]
    fn bundle_contents_refuses_a_makefile_it_cannot_read() {
        for bad in [
            "X86 := hello32\nMEDIA := $(BIN)/clip.mp4\n",
            "X64 :=\nX86 := hello32\nMEDIA := $(BIN)/clip.mp4\n",
            "X64 := hello64 $(if $(HAVE_VK),vktri\nX86 := hello32\nMEDIA := $(BIN)/c.mp4\n",
            "X64 := hello64 bin/x.exe\nX86 := hello32\nMEDIA := $(BIN)/c.mp4\n",
            "X64 := a\nX64 := b\nX86 := hello32\nMEDIA := $(BIN)/c.mp4\n",
            "X64 := a\nX86 := hello32\nMEDIA := media/c.mp4\n",
        ] {
            assert!(canaries(bad).is_err(), "{bad}");
        }
    }

    /// The repository's own Makefile: the full set, Vulkan and .NET canaries included.
    #[test]
    fn bundle_contents_of_the_repository_makefile() {
        let mk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testapps/Makefile");
        let c = canaries(&fs::read_to_string(mk).unwrap()).unwrap();
        for want in [
            "hello64.exe",
            "hello32.exe",
            "d3d11tri.exe",
            "d3d9tri32.exe",
            "vktri32.exe",
            "vktri.exe",
            "nethello.exe",
            "mfplay.exe",
            "inputtest.exe",
        ] {
            assert!(c.exes.iter().any(|e| e == want), "{want}: {:?}", c.exes);
        }
        assert!(c.media.iter().any(|m| m == "clip.mp4"));
    }

    #[test]
    fn bundle_contents_names_what_is_missing() {
        let tmp = std::env::temp_dir().join(format!("wtm-bundle-contents-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("bin")).unwrap();
        fs::create_dir_all(tmp.join("media")).unwrap();
        let set = canaries(MAKEFILE).unwrap();
        for e in &set.exes {
            fs::write(tmp.join("bin").join(e), "MZ").unwrap();
        }
        for m in &set.media {
            fs::write(tmp.join("media").join(m), "x").unwrap();
        }
        assert!(missing(&tmp, &set).is_empty());
        fs::remove_file(tmp.join("bin/vktri32.exe")).unwrap();
        fs::remove_file(tmp.join("media/COPYING")).unwrap();
        assert_eq!(missing(&tmp, &set), ["bin/vktri32.exe", "media/COPYING"]);
        fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn bundle_contents_tells_real_notices_from_a_placeholder() {
        let tmp = std::env::temp_dir().join(format!("wtm-notices-{}", std::process::id()));
        fs::create_dir_all(&tmp).unwrap();
        let p = tmp.join("n.txt");
        assert!(notices_missing(&p));
        fs::write(&p, "").unwrap();
        assert!(notices_missing(&p));
        fs::write(&p, format!("{NOTICES_PLACEHOLDER}\nrun build:sidecars\n")).unwrap();
        assert!(notices_missing(&p));
        fs::write(&p, NOTICES_PLACEHOLDER).unwrap();
        assert!(notices_missing(&p));
        fs::write(
            &p,
            format!("{OLD_NOTICES_PLACEHOLDER}\nrun build:sidecars\n"),
        )
        .unwrap();
        assert!(
            notices_missing(&p),
            "the placeholder from before the rename"
        );
        fs::write(&p, "jmac third-party notices\n\nreal\n").unwrap();
        assert!(!notices_missing(&p));
        fs::remove_dir_all(&tmp).unwrap();
    }
}
