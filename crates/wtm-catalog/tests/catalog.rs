//! The compiled catalog (WP-0.5): it loads and validates, it carries every INVENTORY artifact
//! with well-formed sha256s, `requires` resolve, selection ids exist, and the seed matches the
//! ARCHITECTURE sections it was taken from. Mutation tests prove each check rejects a bad catalog.

mod common;

use common::{assert_problem, compiled, mutated, problems, repo, sha256_hex};
use std::collections::BTreeSet;
use std::future::Future;
use std::task::{Context, Poll, Waker};
use wtm_catalog::{CatalogError, CompiledCatalog};
use wtm_model::catalog::{Catalog, ChainStep, LogSource, SignatureClass};
use wtm_model::{
    ArtifactId, Bitness, CatalogSource, CoreError, ErrorKind, GfxApi, LaneId, RendererId,
    RendererKind, Tier, UnixPath, VulkanHosting,
};

fn catalog() -> &'static Catalog {
    compiled().catalog()
}

fn id(s: &str) -> ArtifactId {
    ArtifactId::new(s).unwrap()
}

fn rid(s: &str) -> RendererId {
    RendererId::new(s).unwrap()
}

// ---------------------------------------------------------------------------------------------
// The accept line: loads, sha256s well-formed, requires resolvable, selection ids exist.

#[test]
fn compiled_catalog_loads_and_validates() {
    let c = compiled();
    assert!(c.catalog().validate().is_empty());
    // The compiled-in rev is `catalog/rev.toml`'s, whatever it is today (M4 contracts G4: a WP's
    // catalog edit bumps the file, never this test).
    let rev_toml: toml::Table =
        toml::from_str(&std::fs::read_to_string(repo().join("catalog/rev.toml")).unwrap()).unwrap();
    assert_eq!(Some(c.rev().as_str()), rev_toml["rev"].as_str());
    assert!(c.view().is_ok(), "every renderer's artifact resolves");
    let files: BTreeSet<&str> = c.blob().files.keys().map(String::as_str).collect();
    for f in Catalog::FILES {
        assert!(files.contains(f), "{f} is compiled in");
    }
    assert!(c.blob().signature.is_none());
}

/// INVENTORY digests a later, approved pin replaced (`spikes/` is a frozen reference), with the
/// artifact that replaced each.
const SUPERSEDED: &[(&str, &str)] = &[(
    // WineMetalGL 3.7.0 (INVENTORY #11) → 3.9.0 (research 09 item 1, U8; 2026-11-09).
    "7eaaf6d5525494a855ff368d6ce15b753fd213b7d16254f0eddd45b166eac2af",
    "renderer/winemetalgl-3.9.0",
)];

#[test]
fn every_inventory_artifact_is_in_the_catalog() {
    // M0 exit criterion 5: the catalog compiles with every INVENTORY artifact, or with the pin that
    // replaced it (`SUPERSEDED`).
    let inventory = std::fs::read_to_string(repo().join("spikes/INVENTORY.md")).unwrap();
    let pinned: BTreeSet<String> = inventory
        .split(|c: char| !c.is_ascii_hexdigit())
        .filter(|w| w.len() == 64)
        .map(str::to_owned)
        .collect();
    assert_eq!(pinned.len(), 16, "INVENTORY lists 16 archive digests");
    let c = catalog();
    let ours: BTreeSet<String> = c
        .runtimes
        .runtimes
        .iter()
        .map(|r| r.archive.sha256.to_hex())
        .chain(
            c.renderers
                .artifacts
                .iter()
                .chain(&c.components.components)
                .map(|a| a.archive.sha256.to_hex()),
        )
        .collect();
    let missing: Vec<_> = pinned
        .difference(&ours)
        .filter(|d| !SUPERSEDED.iter().any(|(old, _)| old == d))
        .collect();
    assert!(
        missing.is_empty(),
        "INVENTORY digests missing from the catalog: {missing:?}"
    );
    for (old, by) in SUPERSEDED {
        assert!(pinned.contains(*old), "{old} is an INVENTORY digest");
        assert!(!ours.contains(*old), "{old} is superseded, not pinned");
        assert!(
            c.renderers.artifacts.iter().any(|a| a.id.as_str() == *by),
            "{by} replaces {old}"
        );
    }
}

#[test]
fn sha256s_are_well_formed() {
    fn walk(v: &toml::Value, file: &str, seen: &mut BTreeSet<String>) {
        match v {
            toml::Value::Table(t) => {
                for (k, v) in t {
                    if k == "sha256" {
                        let s = v.as_str().unwrap_or_default();
                        assert!(
                            s.len() == 64
                                && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                            "{file}: sha256 {v} is not 64 lowercase hex digits"
                        );
                        seen.insert(s.to_owned());
                    } else {
                        walk(v, file, seen);
                    }
                }
            }
            toml::Value::Array(a) => a.iter().for_each(|v| walk(v, file, seen)),
            _ => {}
        }
    }
    // Every digest in every file, checked one by one: no fixed count, so a WP that pins a new
    // artifact never edits this test (M4 contracts G4).
    let mut seen = BTreeSet::new();
    for (file, text) in &compiled().blob().files {
        if file.ends_with(".toml") {
            walk(&toml::from_str(text).unwrap(), file, &mut seen);
        }
    }
    // Not vacuous: each typed archive digest (runtimes, renderers, components, test games) is one
    // the walk checked.
    let c = catalog();
    let typed: Vec<String> = c
        .runtimes
        .runtimes
        .iter()
        .map(|r| r.archive.sha256.to_hex())
        .chain(
            c.renderers
                .artifacts
                .iter()
                .chain(&c.components.components)
                .chain(&c.testgames.artifacts)
                .map(|a| a.archive.sha256.to_hex()),
        )
        .collect();
    assert!(!typed.is_empty());
    for d in &typed {
        assert!(seen.contains(d), "{d} was not walked");
    }
    // The typed digests round-trip to the same text.
    for r in &catalog().runtimes.runtimes {
        assert!(compiled().blob().files["runtimes.toml"].contains(&r.archive.sha256.to_hex()));
    }
}

#[test]
fn uppercase_or_short_sha256_is_refused() {
    let upper = "67E29FB3D74F363AF39C69BA11F9B13A79812C5DB07CF4748672658E4A200A0E";
    let blob = mutated(
        "runtimes.toml",
        "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e",
        upper,
    );
    match wtm_catalog::load(blob) {
        Err(CatalogError::Parse { file, message }) => {
            assert_eq!(file, "runtimes.toml");
            assert!(message.contains("sha256"), "{message}");
        }
        other => panic!("expected a parse error, got {other:?}"),
    }
    let blob = mutated(
        "renderers.toml",
        "8f260e36b5739e68f3bad613381441385c4dc7b85b78ba8de653d5a6a264529d",
        "8f260e36b5739e68f3bad613381441385c4dc7b85b78ba8de653d5a6a26452",
    );
    assert!(matches!(
        wtm_catalog::load(blob),
        Err(CatalogError::Parse { .. })
    ));
}

#[test]
fn requires_resolve() {
    let c = catalog();
    let sik = c
        .runtimes
        .runtimes
        .iter()
        .find(|r| r.id == id("runtime/sikarugir-11.0_1"))
        .unwrap();
    assert_eq!(sik.requires.len(), 1);
    let req = &sik.requires[0];
    assert_eq!(req.artifact, id("runtime/gcenx-wine-devel-11.21"));
    let provider = c
        .runtimes
        .runtimes
        .iter()
        .find(|r| r.id == req.artifact)
        .unwrap();
    assert!(provider.caps.self_contained);
    let root = UnixPath::new("/data/artifacts/runtimes/gcenx-wine-devel-11.21-9909b486").unwrap();
    let resolved = req.resolve(&root);
    assert_eq!(
        resolved.value,
        "/data/artifacts/runtimes/gcenx-wine-devel-11.21-9909b486/Wine Devel.app/Contents/Resources/wine/lib:\
         /data/artifacts/runtimes/gcenx-wine-devel-11.21-9909b486/Wine Devel.app/Contents/Resources/wine/lib/GStreamer.framework/Libraries:\
         /usr/lib"
    );
    assert_eq!(resolved.env, "DYLD_FALLBACK_LIBRARY_PATH");
    assert_eq!(resolved.must_reach, ["wine", "wineserver"]);
    // Every requirement of every runtime names a catalog runtime.
    for r in &c.runtimes.runtimes {
        for req in &r.requires {
            assert!(
                c.runtimes.runtimes.iter().any(|o| o.id == req.artifact),
                "{}",
                r.id
            );
        }
    }
}

#[test]
fn an_unresolvable_requirement_is_refused() {
    let p = problems(mutated(
        "runtimes.toml",
        "artifact = \"runtime/gcenx-wine-devel-11.21\"",
        "artifact = \"runtime/gcenx-wine-devel-11.22\"",
    ));
    assert_problem(&p, "runtimes.toml", "not a catalog runtime");
}

#[test]
fn a_provider_chain_is_refused() {
    // Gcenx stops being self-contained, so Sikarugir's provider would need a provider itself.
    let p = problems(mutated(
        "runtimes.toml",
        "self_contained = true\nwow64_wined3d_stable = false",
        "self_contained = false\nwow64_wined3d_stable = false",
    ));
    assert_problem(&p, "runtimes.toml", "is not self_contained");
}

#[test]
fn selection_ids_exist() {
    let c = catalog();
    let renderers: BTreeSet<&str> = c
        .renderers
        .renderers
        .iter()
        .map(|r| r.id.as_str())
        .collect();
    for row in &c.selection.rows {
        for step in &row.chain {
            if let ChainStep::Renderer {
                id, vulkan_driver, ..
            } = step
            {
                assert!(renderers.contains(id.as_str()), "{id}");
                if let Some(d) = vulkan_driver {
                    assert!(renderers.contains(d.as_str()), "{d}");
                }
            }
        }
        for r in row.experimental.iter().chain(&row.never) {
            assert!(renderers.contains(r.as_str()), "{r}");
        }
    }
}

#[test]
fn an_unknown_selection_id_is_refused() {
    let p = problems(mutated(
        "selection.toml",
        "{ step = \"renderer\", id = \"cnc-ddraw-7.1.0.0\" }",
        "{ step = \"renderer\", id = \"cnc-ddraw-7.2\" }",
    ));
    assert_problem(&p, "selection.toml", "unknown renderer cnc-ddraw-7.2");
}

// ---------------------------------------------------------------------------------------------
// Loader behaviour (build.rs runs the same code).

#[test]
fn unknown_fields_are_refused_by_file() {
    let blob = mutated(
        "steam.toml",
        "idle_stop_minutes = 10",
        "idle_stop_minutes = 10\nidle_stop_minuts = 5",
    );
    match wtm_catalog::load(blob) {
        Err(CatalogError::Parse { file, message }) => {
            assert_eq!(file, "steam.toml");
            assert!(message.contains("idle_stop_minuts"), "{message}");
        }
        other => panic!("expected a parse error, got {other:?}"),
    }
}

#[test]
fn missing_and_stray_files_are_refused() {
    let mut blob = compiled().blob().clone();
    blob.files.remove("signatures.toml");
    assert_eq!(
        wtm_catalog::load(blob),
        Err(CatalogError::MissingFile("signatures.toml".into()))
    );
    let mut blob = compiled().blob().clone();
    blob.files.insert(
        "steam-client/1/steam_client_win64.manifest".into(),
        String::new(),
    );
    assert!(
        matches!(wtm_catalog::load(blob), Err(CatalogError::UnknownFile(f)) if f.starts_with("steam-client/1/"))
    );
}

#[test]
fn rev_must_be_a_date_plus_counter() {
    assert_eq!(
        wtm_catalog::parse_rev("rev = \"2026-11-02.1\"")
            .unwrap()
            .as_str(),
        "2026-11-02.1"
    );
    for bad in [
        "rev = \"2026-11-02\"",
        "rev = \"2026-11-02.1\"\nnote = \"x\"",
        "",
    ] {
        assert!(
            matches!(wtm_catalog::parse_rev(bad), Err(CatalogError::Parse { ref file, .. }) if file == "rev.toml"),
            "{bad:?}"
        );
    }
}

#[test]
fn compiled_source_serves_the_compiled_blob() {
    let fut = CompiledCatalog.latest();
    let mut fut = std::pin::pin!(fut);
    let blob = match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(r) => r.unwrap(),
        Poll::Pending => panic!("the compiled source never waits"),
    };
    assert_eq!(&blob, compiled().blob());
    assert_eq!(wtm_catalog::load(blob).unwrap().catalog(), catalog());
}

#[test]
fn errors_map_to_integrity() {
    let e: CoreError = CatalogError::MissingFile("steam.toml".into()).into();
    assert_eq!(e.kind, ErrorKind::Integrity);
    assert!(e.detail.unwrap_or_default().contains("steam.toml"));
}

// ---------------------------------------------------------------------------------------------
// wtm-catalog's own checks (each one rejects a bad catalog).

#[test]
fn archives_need_unpacked_size() {
    let p = problems(mutated("renderers.toml", "unpacked_size = 53303976, ", ""));
    assert_problem(&p, "renderers.toml", "needs unpacked_size");
}

#[test]
fn tofu_needs_a_dated_first_seen() {
    let p = problems(mutated(
        "renderers.toml",
        "cnc-ddraw.zip\"], verification = \"tofu\", first_seen = \"2026-11-01\"",
        "cnc-ddraw.zip\"], verification = \"tofu\", first_seen = \"yesterday\"",
    ));
    assert_problem(&p, "renderers.toml", "is not YYYY-MM-DD");
    let p = problems(mutated(
        "renderers.toml",
        "cnc-ddraw.zip\"], verification = \"tofu\", first_seen = \"2026-11-01\"",
        "cnc-ddraw.zip\"], verification = \"tofu\"",
    ));
    assert_problem(&p, "renderers.toml", "tofu verification needs first_seen");
}

#[test]
fn user_fetched_artifacts_are_never_onboarding() {
    let p = problems(mutated(
        "renderers.toml",
        "id = \"renderer/dxvk-3.1.1\"\nname = \"DXVK 3.1.1\"\nversion = \"3.1.1\"",
        "id = \"renderer/dxvk-3.1.1\"\nname = \"DXVK 3.1.1\"\nversion = \"3.1.1\"\nonboarding = true",
    ));
    assert_problem(&p, "renderers.toml", "cannot be part of onboarding");
}

/// Every artifact has a name in plain words, which the app's job rows and notifications show
/// (contract-changes "M4.5: polish" item 1); a name with an id or Wine vocabulary is refused.
#[test]
fn every_artifact_has_a_plain_name() {
    let c = compiled().catalog();
    let ids: Vec<_> = c
        .runtimes
        .runtimes
        .iter()
        .map(|r| r.id.clone())
        .chain(
            c.renderers
                .artifacts
                .iter()
                .chain(&c.components.components)
                .chain(&c.testgames.artifacts)
                .map(|a| a.id.clone()),
        )
        .collect();
    assert!(ids.len() >= 40, "{} artifacts", ids.len());
    for id in &ids {
        let name = c
            .artifact_name(id)
            .unwrap_or_else(|| panic!("{id} has no name"));
        assert!(
            !name.contains('/') && !name.contains(id.as_str()),
            "{id}: {name}"
        );
    }
    assert_eq!(
        c.artifact_name(&wtm_model::ArtifactId::new("runtime/sikarugir-11.0_1").unwrap()),
        Some("Sikarugir 11.0 engine")
    );
    let p = problems(mutated(
        "components.toml",
        "name = \"Valve's Steam installer\"",
        "name = \"Valve's Steam installer for Wine\"",
    ));
    assert_problem(&p, "components.toml", "is not plain words");
}

#[test]
fn a_url_belongs_to_one_artifact() {
    let p = problems(mutated(
        "renderers.toml",
        "https://github.com/doitsujin/dxvk/releases/download/v3.1/dxvk-3.1.tar.gz",
        "https://github.com/doitsujin/dxvk/releases/download/v3.1.1/dxvk-3.1.1.tar.gz",
    ));
    assert_problem(&p, "renderers.toml", "is also used by");
}

#[test]
fn runtimes_respect_the_macos_floor() {
    let p = problems(mutated(
        "runtimes.toml",
        "unix_arch = \"x86_64\"\nmin_macos = \"26.0\"",
        "unix_arch = \"x86_64\"\nmin_macos = \"14.0\"",
    ));
    assert_problem(&p, "runtimes.toml", "below the product floor");
}

#[test]
fn requires_import_marks_exactly_the_imported_renderer() {
    let p = problems(mutated(
        "selection.toml",
        "{ step = \"renderer\", id = \"d3dmetal\", requires_import = true },\n    { step = \"renderer\", id = \"vkd3d-wine\"",
        "{ step = \"renderer\", id = \"d3dmetal\" },\n    { step = \"renderer\", id = \"vkd3d-wine\"",
    ));
    assert_problem(
        &p,
        "selection.toml",
        "requires_import is set exactly for imported renderers",
    );
}

#[test]
fn launcher_signatures_name_a_known_launcher() {
    let p = problems(mutated(
        "signatures.toml",
        "launcher = \"battle-net\"",
        "launcher = \"battlenet\"",
    ));
    assert_problem(&p, "signatures.toml", "is not a launchers.toml id");
}

#[test]
fn signature_renderers_exist() {
    let p = problems(mutated(
        "signatures.toml",
        "renderers = [\"apple-gl\"]",
        "renderers = [\"apple-gl-4.1\"]",
    ));
    assert_problem(&p, "signatures.toml", "unknown renderer apple-gl-4.1");
}

#[test]
fn a_debugging_cef_flag_is_refused() {
    let p = problems(mutated(
        "steam.toml",
        "\"-no-cef-sandbox\"]",
        "\"-no-cef-sandbox\", \"-cef-enable-debugging\"]",
    ));
    assert_problem(&p, "steam.toml", "-cef-enable-debugging");
}

#[test]
fn manifests_must_be_present_and_match_their_build() {
    // Missing from the blob.
    let mut blob = compiled().blob().clone();
    blob.files
        .remove("steam-client/1791918634/steam_client_win64.manifest");
    assert_problem(&problems(blob), "steam.toml", "is not in the catalog");
    // A version that differs from the build.
    let p = problems(mutated(
        "steam-client/1791918634/steam_client_win64.manifest",
        "\"version\"\t\t\"1791918634\"",
        "\"version\"\t\t\"1792618285\"",
    ));
    assert_problem(
        &p,
        "steam.toml",
        "version is 1792618285, steam.toml says 1791918634",
    );
    // Signature block cut off.
    let mut blob = compiled().blob().clone();
    let text = blob
        .files
        .get_mut("steam-client/1792618285/steam_client_win64.manifest")
        .unwrap();
    let cut = text.find("\"kvsign2\"").unwrap();
    text.truncate(cut);
    assert_problem(&problems(blob), "steam.toml", "kvsignatures");
    // A pinned build without a manifest entry.
    let p = problems(mutated(
        "steam.toml",
        "policy = \"pinned\"\nbuild = 1792618285",
        "policy = \"pinned\"\nbuild = 1792618286",
    ));
    assert_problem(&p, "steam.toml", "has no [[client_build]]");
}

#[test]
fn manifest_parser_reads_valve_vdf() {
    let ok = "\"win64\"\n{\n\t\"version\"\t\t\"7\"\n\t\"pkg\"\n\t{\n\t\t\"file\"\t\"a\"\n\t\t\"sha2\"\t\t\"{h}\"\n\t}\n\t\"realm\"\n\t{\n\t\t\"row\"\n\t\t{\n\t\t\t\"sha2\"\t\"{h}\"\n\t\t}\n\t}\n}\n\"kvsignatures\"\n{\n\t\"win64\"\t\"00\"\n}\n"
        .replace("{h}", &"ab".repeat(32));
    assert!(
        wtm_catalog::manifest_problems(7, &ok).is_empty(),
        "{:?}",
        wtm_catalog::manifest_problems(7, &ok)
    );
    assert!(!wtm_catalog::manifest_problems(8, &ok).is_empty());
    let no_sha = ok.replacen(&format!("\"sha2\"\t\t\"{}\"", "ab".repeat(32)), "", 1);
    assert_eq!(
        wtm_catalog::manifest_problems(7, &no_sha),
        ["package pkg has no sha2"]
    );
    assert!(
        wtm_catalog::manifest_problems(7, "\"win64\" {")
            .iter()
            .any(|p| p.contains("not closed"))
    );
    assert!(
        wtm_catalog::manifest_problems(7, "garbage")
            .iter()
            .any(|p| p.contains("not a text VDF"))
    );
}

// ---------------------------------------------------------------------------------------------
// The seed against its sources.

/// §8.3's "Install the game engine" set, checked by what it must hold rather than by ids, so the
/// owners' catalog edits (WP-4.1's Derived DXVK flip merges the two DXVK-macOS archives, M4
/// contracts G4) never touch this test: the two runtimes, one archive of each renderer family
/// §8.3 names, the Steam client's bootstrapper, every id listed once in the catalog, and the
/// "~490 MB" budget.
#[test]
fn onboarding_set_is_section_8_3() {
    let c = catalog();
    let got: BTreeSet<String> = c.onboarding_set().iter().map(ToString::to_string).collect();
    for family in [
        "runtime/sikarugir-",
        "runtime/gcenx-wine-devel-",
        "renderer/moltenvk-",
        "renderer/dxmt-",
        "renderer/dxvk-macos-",
        "renderer/winemetalgl-",
        "renderer/cnc-ddraw-",
        "component/steamsetup-",
    ] {
        assert!(
            got.iter().any(|id| id.starts_with(family)),
            "no {family}* in {got:?}"
        );
    }
    // Nothing experimental, user-fetched or bench-only (§10.2): the families above and no more.
    for id in &got {
        assert!(
            !id.contains("vkd3d")
                && !id.contains("kosmickrisp")
                && !id.starts_with("renderer/dxvk-3"),
            "{id} is not in §8.3's set"
        );
    }
    // The Steam client's bootstrapper is what `steam.toml` builds the client from.
    let setup = c.steam.components.setup.clone();
    assert!(c.onboarding_set().contains(&setup), "{setup}");
    // "one job, ~490 MB" (§8.3): under the 500 MB budget.
    let bytes: u64 = c
        .runtimes
        .runtimes
        .iter()
        .filter(|r| r.onboarding)
        .map(|r| r.archive.size)
        .chain(
            c.renderers
                .artifacts
                .iter()
                .chain(&c.components.components)
                .filter(|a| a.onboarding)
                .map(|a| a.archive.size),
        )
        .sum();
    assert!((400_000_000..500_000_000).contains(&bytes), "{bytes}");
}

#[test]
fn runtimes_match_section_6_and_8_2() {
    let c = catalog();
    let by = |s: &str| c.runtimes.runtimes.iter().find(|r| r.id == id(s)).unwrap();
    let sik = by("runtime/sikarugir-11.0_1");
    assert_eq!(sik.lane, LaneId::cx());
    assert_eq!(
        sik.env.get("SikarugirAppWine11").map(String::as_str),
        Some("1")
    );
    assert_eq!(sik.layout.loader.as_str(), "lib/wine/x86_64-unix/wine");
    assert!(sik.caps.msync && sik.caps.macdrv_functions && !sik.caps.self_contained);
    assert_eq!(sik.caps.gstreamer.as_str(), "yes");
    assert_eq!(sik.caps.cx_prepend_vars.len(), 5);
    assert_eq!(
        sik.requires[0].extra_subpaths[0].as_str(),
        "Wine Devel.app/Contents/Resources/wine/lib/GStreamer.framework/Libraries"
    );
    assert_eq!(sik.vulkan, VulkanHosting::Loader { icd_required: true });

    let gcenx = by("runtime/gcenx-wine-devel-11.21");
    assert_eq!(gcenx.lane, LaneId::upstream());
    assert!(!gcenx.caps.msync && !gcenx.caps.macdrv_functions && gcenx.caps.self_contained);
    assert!(
        !gcenx.caps.wow64_wined3d_stable,
        "12/26 32-bit wined3d crashes [M S01 Q6]"
    );
    assert!(
        gcenx.provenance.redistributable,
        "the only mirrorable runtime (§8.6)"
    );

    let dm = by("runtime/dappermint-winecx-gptk-4.8.1");
    assert_eq!(dm.min_macos.to_string(), "26.0");
    assert_eq!(dm.vulkan, VulkanHosting::DirectMoltenVk {});
    assert!(dm.caps.cx_prepend_vars.is_empty());
    assert!(!dm.onboarding, "installed on demand (§8.2)");
    for r in &c.runtimes.runtimes {
        assert_eq!(r.layout.ntdll.as_str(), "lib/wine/x86_64-unix/ntdll.so");
        assert_eq!(r.unix_arch.as_str(), "x86_64");
    }
}

/// The M3 sitting's row 37 (contract-changes "M3 overnight: shim-identity"): each runtime is a
/// new-WoW64-only build (an `x86_64` loader, no `i386-unix`), whose ntdll re-launches a 32-bit
/// program as `start.exe /exec` in a child outside the shim unless `WINEARCH=wow64`. So every
/// runtime carries the quirk, which reaches every process through its `PrefixEnv`, and no
/// renderer env overrides it.
#[test]
fn every_runtime_runs_a_32_bit_program_in_the_spawned_process() {
    let c = catalog();
    for r in &c.runtimes.runtimes {
        assert_eq!(r.unix_arch.as_str(), "x86_64", "{}", r.id);
        assert_eq!(
            r.env.get("WINEARCH").map(String::as_str),
            Some("wow64"),
            "{}",
            r.id
        );
        assert!(
            r.to_spec()
                .quirks
                .iter()
                .any(|q| q == &wtm_model::EnvQuirk::set("WINEARCH", "wow64")),
            "{}",
            r.id
        );
    }
    for r in &c.renderers.renderers {
        assert!(
            r.env.iter().all(|q| q.key != "WINEARCH"),
            "{} must not change WINEARCH",
            r.id
        );
    }
}

#[test]
fn every_row_has_a_working_default_on_sikarugir() {
    // The default lane is Sikarugir (§10.3): each API's chain must offer a renderer that
    // installs there, and every renderer must install on some catalog lane.
    let c = catalog();
    let view = compiled().view().unwrap();
    let sik = c
        .runtimes
        .runtimes
        .iter()
        .find(|r| r.id == id("runtime/sikarugir-11.0_1"))
        .unwrap();
    for row in &c.selection.rows {
        let ok = row.chain.iter().any(|s| match s {
            ChainStep::Renderer {
                id,
                requires_import: false,
                ..
            } => view
                .renderers
                .iter()
                .find(|r| &r.id == id)
                .and_then(|r| r.strategy_for(&sik.lane, &sik.caps))
                .is_some(),
            _ => false,
        });
        assert!(
            ok,
            "{:?}/{:?} has no downloadable renderer that installs on Sikarugir",
            row.api, row.bitness
        );
    }
    for r in &view.renderers {
        if r.kind == RendererKind::VulkanDriver {
            continue;
        }
        assert!(
            c.runtimes
                .runtimes
                .iter()
                .any(|rt| r.strategy_for(&rt.lane, &rt.caps).is_some()),
            "{} installs on no catalog lane",
            r.id
        );
    }
    // DXMT needs WINEDLLPATH_DXMT: no strategy on Gcenx or dappermint (S02 §6, §15).
    let dxmt = view
        .renderers
        .iter()
        .find(|r| r.id == rid("dxmt-0.80"))
        .unwrap();
    for other in [
        "runtime/gcenx-wine-devel-11.21",
        "runtime/dappermint-winecx-gptk-4.8.1",
    ] {
        let rt = c
            .runtimes
            .runtimes
            .iter()
            .find(|r| r.id == id(other))
            .unwrap();
        assert!(dxmt.strategy_for(&rt.lane, &rt.caps).is_none(), "{other}");
    }
}

#[test]
fn selection_matches_section_10_2() {
    let s = &catalog().selection;
    let ids = |api, bits| -> Vec<String> {
        s.row(api, bits)
            .unwrap()
            .chain
            .iter()
            .map(|step| match step {
                ChainStep::Renderer { id, .. } => id.to_string(),
                ChainStep::EngineSwitch { to } => format!("engine-switch:{}", to.as_str()),
                ChainStep::Api { api } => format!("api:{}", api.as_str()),
            })
            .collect()
    };
    use Bitness::{X64, X86};
    assert_eq!(
        ids(GfxApi::D3d12, X64),
        ["d3dmetal", "vkd3d-wine", "engine-switch:d3d11", "api:d3d11"]
    );
    assert_eq!(
        ids(GfxApi::D3d12, X86),
        ["vkd3d-wine", "engine-switch:d3d11", "api:d3d11"]
    );
    assert_eq!(
        ids(GfxApi::D3d11, X64),
        ["dxmt-0.80", "dxvk-macos-1.10.3", "d3dmetal"]
    );
    assert_eq!(ids(GfxApi::D3d11, X86), ["dxmt-0.80", "dxvk-macos-1.10.3"]);
    for b in [X64, X86] {
        assert_eq!(ids(GfxApi::D3d10, b), ["dxmt-0.80", "dxvk-macos-1.10.3"]);
        // CCR-0R.2-2 (decided at M1 kickoff): GL first, because wined3d-VK draws nothing for
        // SM1-3 vertex shaders on Sikarugir + MoltenVK 1.4.2 [M WP-0R.2].
        for api in [GfxApi::D3d9, GfxApi::D3d8, GfxApi::D3d7] {
            assert_eq!(ids(api, b), ["wined3d-gl", "wined3d-vk"]);
        }
        assert_eq!(ids(GfxApi::Ddraw, b), ["cnc-ddraw-7.1.0.0", "wined3d-gl"]);
        assert_eq!(ids(GfxApi::OpenGl, b), ["winemetalgl-3.9.0", "apple-gl"]);
        assert_eq!(ids(GfxApi::Vulkan, b), ["winevulkan"]);
    }
    // Every API has a row; Vulkan-based steps pin MoltenVK 1.4.2 (§2).
    for api in GfxApi::ALL {
        assert!(
            s.row(api, X64).is_some() && s.row(api, X86).is_some(),
            "{api:?}"
        );
    }
    let view = compiled().view().unwrap();
    for row in &s.rows {
        for step in &row.chain {
            if let ChainStep::Renderer {
                id, vulkan_driver, ..
            } = step
            {
                let r = view.renderers.iter().find(|r| &r.id == id).unwrap();
                match (&r.vulkan_driver, vulkan_driver) {
                    (Some(req), Some(d)) => {
                        assert_eq!(d, &rid("moltenvk-1.4.2"));
                        assert!(req.candidates.contains(d), "{id}");
                    }
                    (None, None) => {}
                    other => {
                        panic!("{id}: renderer and chain disagree on the Vulkan driver: {other:?}")
                    }
                }
            }
        }
    }
    assert_eq!(
        s.row(GfxApi::D3d12, X64).unwrap().experimental,
        [rid("vkd3d-proton-macos-4.8")]
    );
    assert!(
        s.row(GfxApi::D3d12, X86)
            .unwrap()
            .never
            .contains(&rid("d3dmetal"))
    );
}

#[test]
fn renderers_follow_the_verified_install_mechanics() {
    let view = compiled().view().unwrap();
    let r = |s: &str| view.renderers.iter().find(|r| r.id == rid(s)).unwrap();
    // Experimental renderers are user-fetched and never redistributable (§10.2).
    let c = catalog();
    for x in view
        .renderers
        .iter()
        .filter(|x| x.tier == Tier::Experimental)
    {
        let a = x.artifact.as_ref().unwrap();
        let entry = c.renderers.artifacts.iter().find(|e| e.id == a.id).unwrap();
        assert!(
            entry.provenance.user_fetched && !entry.provenance.redistributable,
            "{}",
            x.id
        );
    }
    // D3DMetal is never downloaded (hard rule 2).
    let d3dm = r("d3dmetal");
    assert_eq!(d3dm.kind, RendererKind::Imported);
    assert!(d3dm.artifact.is_none());
    assert!(
        !c.renderers
            .artifacts
            .iter()
            .any(|a| a.id.as_str().contains("d3dmetal") || a.id.as_str().contains("gptk"))
    );
    // VKD3D-Proton runs only as the whole package (S02 §5, §14).
    let links = |s: &str| -> BTreeSet<String> {
        r(s).strategies
            .iter()
            .flat_map(|rule| match &rule.strategy {
                wtm_model::InstallStrategy::PrefixLink { links, .. } => links
                    .iter()
                    .map(|l| format!("{}:{}", l.arch.as_str(), l.name.as_str()))
                    .collect(),
                _ => Vec::new(),
            })
            .collect()
    };
    assert_eq!(
        links("vkd3d-proton-macos-4.8"),
        [
            "x64:d3d10core",
            "x64:d3d11",
            "x64:d3d12",
            "x64:d3d12core",
            "x64:dxgi"
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    );
    // WineMetalGL needs both the forwarder and its own DLL in the prefix (S02 §10).
    assert_eq!(links("winemetalgl-3.9.0").len(), 4);
    assert!(
        r("winemetalgl-3.9.0")
            .env
            .iter()
            .any(|e| e.key == "WINEDLLPATH" && e.value.starts_with("{root}/"))
    );
    // MoltenVK 1.4.2's ICD inside the official archive.
    assert_eq!(
        r("moltenvk-1.4.2").icd.as_ref().unwrap().as_str(),
        "MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json"
    );
    // cnc-ddraw reads `ddraw.ini` beside its DLL: its link writes the archive's own copy there
    // with borderless fullscreen and the aspect ratio kept (the user's default, 2026-11-10; keys
    // the archive's ini documents, `dev_archives`). No other link declares a config.
    let configs: Vec<String> = view
        .renderers
        .iter()
        .flat_map(|x| x.strategies.iter().map(move |rule| (x, rule)))
        .flat_map(|(x, rule)| match &rule.strategy {
            wtm_model::InstallStrategy::PrefixLink { links, .. } => links
                .iter()
                .filter_map(|l| {
                    let c = l.config.as_ref()?;
                    let set: Vec<String> = c.set.iter().map(|(k, v)| format!("{k}={v}")).collect();
                    Some(format!(
                        "{}:{} {} [{}] {}",
                        x.id,
                        l.name,
                        c.file,
                        c.section,
                        set.join(" ")
                    ))
                })
                .collect(),
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(
        configs,
        ["cnc-ddraw-7.1.0.0:ddraw ddraw.ini [ddraw] fullscreen=true maintas=true windowed=true"]
    );
}

#[test]
fn steam_matches_section_12_and_wp_0r_4() {
    let c = compiled();
    let s = &c.catalog().steam;
    assert_eq!(s.client.build, 1792618285);
    assert_eq!(
        s.client.cef_flags,
        [
            "-cef-disable-gpu",
            "-cef-disable-gpu-compositing",
            "-no-cef-sandbox"
        ]
    );
    assert_eq!(
        s.client.env.get("LC_ALL").map(String::as_str),
        Some("en_US.UTF-8")
    );
    assert_eq!(s.client.idle_stop_minutes, 10);
    let builds: Vec<(u32, bool)> = s.builds.iter().map(|b| (b.build, b.live)).collect();
    assert_eq!(builds, [(1792618285, true), (1791918634, false)]);
    let toml = &c.blob().files["steam.toml"];
    for line in [
        "default = \"steamroom\"",
        "library_location = \"shared\"",
        "drives = \"scoped\"",
        "default = \"via-api\"",
    ] {
        assert!(toml.contains(line), "{line}");
    }
    // Valve's manifest bytes, unmodified (sha256 as fetched in spike 03 / WP-0R.4).
    assert_eq!(
        sha256_hex(c.steam_manifest(1792618285).unwrap().as_bytes()),
        "0b12d3072042b2f2aa7b5bc0677c686210465438de981340bb46ac717b1caab8"
    );
    assert_eq!(
        sha256_hex(c.steam_manifest(1791918634).unwrap().as_bytes()),
        "af872daa428cdabfdd4e4299466908f9df64dca02d272013ceda9007c82a7fe3"
    );
    assert_eq!(c.pinned_steam_manifest(), c.steam_manifest(1792618285));
    assert!(c.steam_manifest(1).is_none());
    // The components it names.
    let comp = |a: &ArtifactId| {
        c.catalog()
            .components
            .components
            .iter()
            .find(|x| &x.id == a)
            .unwrap()
    };
    let setup = comp(&s.components.setup);
    assert_eq!(
        setup.archive.sha256.to_hex(),
        "7d3654531c32d941b8cae81c4137fc542172bfa9635f169cb392f245a0a12bcb"
    );
    assert_eq!(setup.archive.size, 2_380_800);
    let dd = comp(&s.components.depotdownloader);
    assert_eq!(
        dd.archive.sha256.to_hex(),
        "60e80c7c496f3f9a079cd3c62036b35d088c27bc0149baf38f009eb57a52f6a5"
    );
}

#[test]
fn signatures_cover_the_section_10_5_classes() {
    let sigs = &catalog().signatures;
    let classes: BTreeSet<SignatureClass> = sigs.signatures.iter().map(|s| s.class).collect();
    for c in [
        SignatureClass::Drm,
        SignatureClass::Launcher,
        SignatureClass::DiskFull,
        SignatureClass::Cpu,
        SignatureClass::Renderer,
        SignatureClass::Crash,
        SignatureClass::Msync,
        SignatureClass::SteamClient,
        SignatureClass::Expected,
    ] {
        assert!(classes.contains(&c), "{c:?}");
    }
    let hit = |src, line: &str| sigs.first_match(src, line).map(|s| s.id.as_str());
    // The "wineserver died" pair (CCR-0R.4-2), verbatim from WP-0R.4.
    assert_eq!(
        hit(
            LogSource::WineserverLog,
            "Assertion failed: (info->count), function enum_tcp_connections, file sock.c, line 4526."
        ),
        Some("wineserver-died")
    );
    assert_eq!(
        hit(
            LogSource::WineLog,
            "0128:err:sync:server_register_wait Failed to send server register wait: 0x10000003"
        ),
        Some("wineserver-died-orphan")
    );
    // §10.5 order: DRM, launcher and disk-full outrank renderer classes.
    assert_eq!(
        hit(
            LogSource::WineLog,
            "[S_API FAIL] SteamAPI_Init() failed; VK_ERROR_DEVICE_LOST"
        ),
        Some("steam-api-init-failed")
    );
    assert_eq!(
        hit(
            LogSource::WineLog,
            "write: No space left on device (DXGI_ERROR_DEVICE_HUNG)"
        ),
        Some("disk-full")
    );
    assert_eq!(
        hit(
            LogSource::WineLog,
            "starting EADesktop.exe; err:   Failed to initialize DXVK."
        ),
        Some("ea-app-handoff")
    );
    // Measured renderer lines.
    assert_eq!(
        hit(LogSource::WineLog, "err:   Failed to initialize DXVK."),
        Some("dxvk-init-failed")
    );
    assert_eq!(
        hit(
            LogSource::WineLog,
            "0024:err:d3d_shader:shader_spirv_compile_shader Failed to compile shader, ret -4."
        ),
        Some("wined3d-vk-shader-compile")
    );
    assert_eq!(
        hit(LogSource::WineLog, "0130:err:sync:msync_init msync: bad"),
        Some("msync-init")
    );
    // Passing-run noise does not match.
    assert_eq!(
        hit(
            LogSource::WineLog,
            "[mvk-warn] VK_ERROR_FEATURE_NOT_PRESENT: Metal does not support buffer robustness."
        ),
        None
    );
    // The pin's silent fallback is a Steam-client signature on the bootstrap log only.
    assert_eq!(
        hit(
            LogSource::SteamBootstrap,
            "Downloading manifest: https://client-update.steamstatic.com/steam_client_win64"
        ),
        Some("steam-pin-fallback")
    );
    assert_eq!(
        hit(
            LogSource::WineLog,
            "client-update.steamstatic.com/steam_client_win64"
        ),
        None
    );
}

/// Markers are WP-4.6's data (M4 contracts G4): this checks their shape when present, never
/// their number, so filling `launchers.toml` touches no Core test.
#[test]
fn launcher_markers_are_well_formed_when_present() {
    let l = &catalog().launchers.launchers;
    let ids: BTreeSet<&str> = l.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(ids.len(), l.len(), "launcher ids are unique");
    // The four §10.1 names that signatures.toml's hand-off signatures use.
    for want in ["ea-app", "ubisoft-connect", "rockstar", "battle-net"] {
        assert!(ids.contains(want), "{want} is listed");
    }
    // A relative path whose components are plain names (a `*` wildcard never crosses `/`).
    let relative = |m: &str| {
        !m.is_empty()
            && !m.starts_with('/')
            && !m.contains('\\')
            && m.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
    };
    // One file name: no separator at all.
    let name = |m: &str| !m.is_empty() && !m.contains('/') && !m.contains('\\') && m != "..";
    for x in l {
        assert!(
            !x.id.is_empty()
                && x.id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "{}: ids are lowercase-hyphenated",
            x.id
        );
        assert!(!x.name.trim().is_empty(), "{}: a name", x.id);
        assert!(
            x.badge.starts_with("Needs ") && !x.explanation.trim().is_empty(),
            "{}: UX text",
            x.id
        );
        for m in &x.files {
            assert!(relative(m), "{}: files marker {m:?}", x.id);
        }
        for m in x.file_names.iter().chain(&x.installers) {
            assert!(name(m), "{}: file-name marker {m:?}", x.id);
        }
        for m in x.pics_keys.iter().chain(&x.not_if_pics_args) {
            assert!(
                !m.trim().is_empty() && m.trim() == m,
                "{}: PICS marker {m:?}",
                x.id
            );
        }
    }
}

/// `[handoff]` (M4 contracts G2, research 4.6-R): the two Mac apps a title is handed to, by
/// bundle id. Valve's is fixed; steamac's must at least be a reverse-DNS id.
#[test]
fn handoff_names_the_mac_apps_by_bundle_id() {
    let h = catalog()
        .steam
        .handoff
        .as_ref()
        .expect("steam.toml has [handoff]");
    assert_eq!(h.native_steam_bundle_id, "com.valvesoftware.steam");
    let steamac = h.steamac_bundle_id.as_deref().expect("steamac's bundle id");
    let parts: Vec<&str> = steamac.split('.').collect();
    assert!(
        parts.len() >= 3
            && parts.iter().all(|p| {
                !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }),
        "{steamac} is a reverse-DNS bundle id"
    );
}

#[test]
fn sha256_known_answers() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
}

/// Every artifact at a glance, so a reviewer sees what a catalog change does to the pins.
#[test]
fn artifact_summary() {
    let c = catalog();
    let mut lines = Vec::new();
    for r in &c.runtimes.runtimes {
        lines.push(format!(
            "{} {} sha8={} size={} unpacked={} {:?} onboarding={} redistributable={}",
            r.id,
            r.version,
            r.archive.sha256.sha8(),
            r.archive.size,
            r.archive.unpacked_size.unwrap_or(0),
            r.archive.verification,
            r.onboarding,
            r.provenance.redistributable,
        ));
    }
    for a in c.renderers.artifacts.iter().chain(&c.components.components) {
        lines.push(format!(
            "{} {} sha8={} size={} unpacked={} {:?} onboarding={} redistributable={} user_fetched={}",
            a.id,
            a.version,
            a.archive.sha256.sha8(),
            a.archive.size,
            a.archive.unpacked_size.unwrap_or(0),
            a.archive.verification,
            a.onboarding,
            a.provenance.redistributable,
            a.provenance.user_fetched,
        ));
    }
    for r in &c.renderers.renderers {
        lines.push(format!(
            "renderer {} {:?} {:?} artifact={}",
            r.id,
            r.kind,
            r.tier,
            r.artifact.as_ref().map_or("-".into(), ToString::to_string)
        ));
    }
    insta::assert_snapshot!(lines.join("\n"));
}
