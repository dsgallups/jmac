//! Opt-in: the pre-scan accepts every real catalog archive in `$DEV/downloads` (no network, no
//! extraction). `cargo nextest run -p wtm-fetch --run-ignored only`.
//!
//! Each archive is found by its first URL's file name and size, and scanned with the catalog's
//! limits (1.5 × `unpacked_size`). The point is that the safety rules (no absolute or escaping
//! links, no duplicates, no special files, …) refuse nothing a real upstream archive contains.

use std::path::{Path, PathBuf};
use wtm_fetch::InstallSpec;
use wtm_fetch::archive::{Source, scan};
use wtm_model::CatalogRev;
use wtm_model::catalog::Catalog;

fn repo_catalog() -> Catalog {
    macro_rules! file {
        ($f:literal) => {
            match toml::from_str(include_str!(concat!("../../../catalog/", $f))) {
                Ok(v) => v,
                Err(e) => panic!("{}: {e}", $f),
            }
        };
    }
    Catalog {
        rev: CatalogRev::new("2026-11-02.2").unwrap(),
        runtimes: file!("runtimes.toml"),
        renderers: file!("renderers.toml"),
        selection: file!("selection.toml"),
        signatures: file!("signatures.toml"),
        steam: file!("steam.toml"),
        components: file!("components.toml"),
        testgames: file!("testgames.toml"),
        macos: file!("macos.toml"),
        launchers: file!("launchers.toml"),
        redists: file!("redists.toml"),
        winetricks: file!("winetricks.toml"),
    }
}

fn find(dir: &Path, name: &str, size: u64, out: &mut Option<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(m) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if m.is_dir() {
            find(&p, name, size, out);
        } else if m.is_file() && m.len() == size && p.file_name().is_some_and(|n| n == name) {
            out.get_or_insert(p);
        }
    }
}

#[test]
#[ignore = "needs the spike archives in $DEV/downloads"]
fn dev_archives_pass_the_pre_scan() {
    let home = std::env::var("HOME").unwrap();
    let downloads = PathBuf::from(home).join("Library/Application Support/wintomac-dev/downloads");
    let mut checked = 0;
    let mut problems = Vec::new();
    for spec in InstallSpec::all(&repo_catalog()) {
        let mut found = None;
        let url_name = spec.archive.urls[0]
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        find(&downloads, &url_name, spec.archive.size, &mut found);
        let Some(path) = found else {
            eprintln!("{}: not in $DEV/downloads", spec.id());
            continue;
        };
        let name = spec.file_name();
        let src = Source {
            path: &path,
            format: spec.archive.format,
            file_name: &name,
            single_file_exec: spec.unix_arch.is_some(),
            limits: spec.limits(),
        };
        let t = std::time::Instant::now();
        match scan(src, &|| false) {
            Ok(r) => eprintln!(
                "{}: ok, {} files, {} dirs, {} links, {} hard links, {} bytes ({:?})",
                spec.id(),
                r.files,
                r.dirs,
                r.symlinks,
                r.hardlinks,
                r.total,
                t.elapsed()
            ),
            Err(e) => problems.push(format!("{}: {e}", spec.id())),
        }
        checked += 1;
    }
    assert!(problems.is_empty(), "{problems:#?}");
    assert!(checked >= 10, "only {checked} archives found");
}
