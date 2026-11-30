//! WP-1.2 task 1 on the real runtime trees (no Wine runs): `wtm-runtime`'s facts for every
//! catalog runtime installed in the dev data root's store (`$DEV/home`, where `wintomac artifacts
//! import-local "$DEV/downloads"` installs the onboarding set) or in the prefix cases' own store
//! (`$DEV/it/cache/wp12`), through the product's providers over `StoreTrees`. The dev root is read
//! through its receipts only (no database is opened).
#![cfg(feature = "wine-it")]

use std::sync::Arc;
use wtm_model::*;
use wtm_runtime::{ArtifactTrees, FnTrees, LaneFamily, LaneProvider, StoreTrees};
use wtm_testkit::DevArtifacts;

#[tokio::test]
async fn runtime_facts_on_the_installed_trees() {
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let dev = DevArtifacts::from_env(catalog.clone()).unwrap();
    let home = StoreTrees::new(dev.dev_dir().join("home"));
    let own = StoreTrees::new(dev.dev_dir().join("it/cache/wp12"));
    let trees: Arc<dyn ArtifactTrees> = Arc::new(FnTrees(move |a: &ArtifactRef| {
        home.root(a).or_else(|| own.root(a))
    }));
    let data = tempfile::tempdir().unwrap();
    let host = wtm_runtime::host::host_macos().unwrap();
    let mut seen = 0;
    let mut declaring = 0;
    for spec in catalog.runtime_specs() {
        let Some(root) = trees.root(&spec.artifact) else {
            continue;
        };
        // The alias's two strings (§9.6): nothing else fails until Valve's window is black.
        if spec.caps.webhelper_in_process_gpu {
            let wine = root
                .as_path()
                .join(spec.layout.root.as_str())
                .join(spec.layout.lib_wine.as_str());
            // `steam.exe` and the webhelper may differ in bitness, so both builds count.
            for arch in ["x86_64-windows", "i386-windows"] {
                let dll = wine.join(arch).join("kernelbase.dll");
                let bytes =
                    std::fs::read(&dll).unwrap_or_else(|e| panic!("{}: {e}", dll.display()));
                for needle in ["\\Tools\\Launcher.exe", " --in-process-gpu"] {
                    assert!(
                        holds_utf16(&bytes, needle),
                        "{} declares webhelper_in_process_gpu, but {} has no UTF-16 {needle:?}",
                        spec.artifact.id,
                        dll.display()
                    );
                }
            }
            declaring += 1;
        }
        // A committed store tree has no write bit (§5 rule 10).
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(root.as_path()).unwrap().permissions(),
        );
        assert_eq!(mode & 0o222, 0, "{root} is read-only");
        let family = LaneFamily::of(&spec.artifact.id).unwrap();
        let p = LaneProvider::new(family, catalog.clone(), trees.clone(), data.path(), host);
        if !family.runs_on(&spec, host) {
            assert!(p.offers(&catalog).is_empty());
            continue;
        }
        let rt = p.provision(&spec, &JobCx::detached()).await.unwrap();
        seen += 1;
        assert_eq!(rt.root, root);
        for f in [&rt.loader, &rt.ntdll, &rt.wineserver] {
            assert!(f.as_path().is_file(), "{f}");
        }
        // Sikarugir: the Gcenx provider's lib/ and its GStreamer libraries reach wine and
        // wineserver (CCR-0R.2-1), and GST_REGISTRY points under the data root.
        if family == LaneFamily::Sikarugir {
            let r = &rt.requires.0[0];
            assert_eq!(r.must_reach, ["wine", "wineserver"]);
            assert!(
                r.extra_paths[0]
                    .as_path()
                    .join("libgstreamer-1.0.0.dylib")
                    .exists()
            );
            let gst = rt.base_env.get("GST_REGISTRY").unwrap();
            assert!(gst.starts_with(data.path().to_str().unwrap()), "{gst}");
            let p = fixtures_prefix(&rt, data.path());
            let env = PrefixEnv::new(&p, &rt, &rt.requires).unwrap();
            assert!(
                env.get("DYLD_FALLBACK_LIBRARY_PATH")
                    .unwrap()
                    .contains("GStreamer.framework/Libraries")
            );
            assert_eq!(env.get("SikarugirAppWine11"), Some("1"));
        }
    }
    assert!(
        seen >= 2,
        "Sikarugir and Gcenx are installed (`wintomac artifacts import-local \"$DEV/downloads\"` \
         with WINTOMAC_HOME=\"$DEV/home\")"
    );
    assert!(declaring >= 1, "Sikarugir declares the webhelper switch");
}

/// `needle` as UTF-16LE anywhere in `bytes`, at either alignment.
fn holds_utf16(bytes: &[u8], needle: &str) -> bool {
    let wide: Vec<u8> = needle.encode_utf16().flat_map(u16::to_le_bytes).collect();
    bytes.windows(wide.len()).any(|w| w == wide.as_slice())
}

fn fixtures_prefix(rt: &InstalledRuntime, dir: &std::path::Path) -> InstalledPrefix {
    wtm_testkit::fixtures::scratch_prefix(dir, "facts", rt, SyncMode::Msync).unwrap()
}
