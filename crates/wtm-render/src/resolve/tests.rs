use super::*;
use wtm_model::catalog::{Catalog, RendererEntry};
use wtm_model::{CxVar, RelPath};

fn catalog() -> &'static Catalog {
    wtm_catalog::compiled().unwrap().catalog()
}

fn runtime(id: &str) -> RuntimeSpec {
    catalog()
        .runtime_specs()
        .into_iter()
        .find(|r| r.artifact.id.as_str() == id)
        .unwrap()
}

fn renderers() -> Vec<RendererSpec> {
    catalog().renderer_specs().unwrap()
}

fn spec(id: &str) -> RendererSpec {
    renderers()
        .into_iter()
        .find(|r| r.id.as_str() == id)
        .unwrap_or_else(|| panic!("no renderer {id}"))
}

const SIK: &str = "runtime/sikarugir-11.0_1";
const GCENX: &str = "runtime/gcenx-wine-devel-11.21";
const DAPPER: &str = "runtime/dappermint-winecx-gptk-4.8.1";

/// A short description of an outcome, for table-driven checks.
fn outcome(r: &Result<Resolution, RejectReason>) -> String {
    match r {
        Ok(res) => {
            let kind = match &res.strategy {
                InstallStrategy::EnvPrepend { var, .. } => format!("env-prepend:{}", var.env_key()),
                InstallStrategy::AddOnlyPath { .. } => "add-only-path".into(),
                InstallStrategy::PrefixLink { .. } => "prefix-link".into(),
                InstallStrategy::RuntimeClone { .. } => "runtime-clone".into(),
                InstallStrategy::EnvOnly {} => "env-only".into(),
            };
            format!("{kind}/{:?}", res.flavour)
        }
        Err(e) => format!("rejected:{}", e.key()),
    }
}

#[test]
fn every_catalog_renderer_on_every_lane() {
    let sik = runtime(SIK);
    let gcenx = runtime(GCENX);
    let dapper = runtime(DAPPER);
    // (renderer, bitness, Sikarugir, Gcenx, dappermint)
    let table: &[(&str, Option<Bitness>, &str, &str, &str)] = &[
        (
            "dxmt-0.80",
            Some(Bitness::X64),
            "env-prepend:WINEDLLPATH_DXMT/Builtin",
            "rejected:lane_caps",
            "rejected:no_strategy",
        ),
        (
            "dxmt-0.80",
            Some(Bitness::X86),
            "env-prepend:WINEDLLPATH_DXMT/Builtin",
            "rejected:lane_caps",
            "rejected:no_strategy",
        ),
        (
            "dxvk-macos-1.10.3",
            Some(Bitness::X64),
            "env-prepend:WINEDLLPATH_DXVK/Builtin",
            "rejected:no_strategy",
            "rejected:no_strategy",
        ),
        (
            "dxvk-macos-1.10.3-native",
            Some(Bitness::X86),
            "prefix-link/Native",
            "prefix-link/Native",
            "prefix-link/Native",
        ),
        (
            "wined3d-gl",
            Some(Bitness::X86),
            "env-only/Wine",
            "env-only/Wine",
            "env-only/Wine",
        ),
        (
            "wined3d-vk",
            Some(Bitness::X64),
            "env-only/Wine",
            "env-only/Wine",
            "env-only/Wine",
        ),
        (
            "vkd3d-wine",
            Some(Bitness::X86),
            "env-only/Wine",
            "env-only/Wine",
            "env-only/Wine",
        ),
        (
            "winevulkan",
            None,
            "env-only/Wine",
            "env-only/Wine",
            "env-only/Wine",
        ),
        (
            "winemetalgl-3.9.0",
            Some(Bitness::X64),
            "prefix-link/Native",
            "prefix-link/Native",
            "prefix-link/Native",
        ),
        (
            "apple-gl",
            Some(Bitness::X64),
            "env-only/Wine",
            "env-only/Wine",
            "env-only/Wine",
        ),
        (
            "cnc-ddraw-7.1.0.0",
            Some(Bitness::X86),
            "prefix-link/Native",
            "prefix-link/Native",
            "prefix-link/Native",
        ),
        (
            "cnc-ddraw-7.1.0.0",
            Some(Bitness::X64),
            "rejected:bitness",
            "rejected:bitness",
            "rejected:bitness",
        ),
        (
            "d3dmetal",
            Some(Bitness::X64),
            "env-prepend:WINEDLLPATH_D3DMETAL/Imported",
            "rejected:lane_caps",
            "runtime-clone/Imported",
        ),
        (
            "d3dmetal",
            Some(Bitness::X86),
            "rejected:bitness",
            "rejected:bitness",
            "rejected:bitness",
        ),
        (
            "vkd3d-proton-macos-4.8",
            Some(Bitness::X64),
            "prefix-link/Native",
            "prefix-link/Native",
            "prefix-link/Native",
        ),
        (
            "vkd3d-proton-macos-4.8",
            Some(Bitness::X86),
            "rejected:bitness",
            "rejected:bitness",
            "rejected:bitness",
        ),
        (
            "dxvk-3.1.1",
            Some(Bitness::X86),
            "prefix-link/Native",
            "prefix-link/Native",
            "prefix-link/Native",
        ),
        (
            "moltenvk-1.4.2",
            None,
            "rejected:lane_caps",
            "rejected:lane_caps",
            "rejected:lane_caps",
        ),
    ];
    for (id, bits, want_sik, want_gcenx, want_dapper) in table {
        let s = spec(id);
        for (rt, want) in [
            (&sik, want_sik),
            (&gcenx, want_gcenx),
            (&dapper, want_dapper),
        ] {
            let got = outcome(&resolve(&s, &Lane::from(rt), *bits));
            assert_eq!(&got, want, "{id} {bits:?} on {}", rt.artifact.id);
        }
    }
    // The table covers every catalog renderer.
    let covered: std::collections::BTreeSet<&str> = table.iter().map(|t| t.0).collect();
    for r in renderers() {
        assert!(
            covered.contains(r.id.as_str()) || r.kind == RendererKind::VulkanDriver,
            "{} is not in the table",
            r.id
        );
    }
}

#[test]
fn needs_and_reasons() {
    let sik = runtime(SIK);
    let lane = Lane::from(&sik);
    let dxmt = resolve(&spec("dxmt-0.80"), &lane, Some(Bitness::X64)).unwrap();
    assert_eq!(dxmt.needs.len(), 1);
    assert!(
        matches!(&dxmt.needs[0], ArtifactNeed::Catalog(a) if a.id.as_str() == "renderer/dxmt-0.80")
    );
    assert_eq!(
        dxmt.pe_dirs.unwrap().x64.unwrap().as_str(),
        "v0.80/x86_64-windows"
    );
    let wined3d = resolve(&spec("wined3d-gl"), &lane, None).unwrap();
    assert!(wined3d.needs.is_empty() && wined3d.pe_dirs.is_none());
    let d3dm = resolve(&spec("d3dmetal"), &lane, Some(Bitness::X64)).unwrap();
    assert_eq!(d3dm.needs, [ArtifactNeed::Imported]);

    let gcenx = runtime(GCENX);
    match resolve(&spec("dxmt-0.80"), &Lane::from(&gcenx), None) {
        Err(RejectReason::LaneCaps { lane, missing }) => {
            assert_eq!(lane.as_str(), "upstream");
            assert_eq!(missing, "macdrv_functions=true");
        }
        other => panic!("{other:?}"),
    }
    match resolve(&spec("dxvk-macos-1.10.3"), &Lane::from(&gcenx), None) {
        Err(RejectReason::NoStrategy { lane }) => assert_eq!(lane.as_str(), "upstream"),
        other => panic!("{other:?}"),
    }
    let req = LaneCapsReq {
        cx_prepend: Some(CxVar::D3dmetal),
        ..LaneCapsReq::default()
    };
    assert_eq!(
        missing_caps(&req, &Lane::from(&gcenx)).as_deref(),
        Some("cx_prepend=WINEDLLPATH_D3DMETAL")
    );
    assert_eq!(missing_caps(&req, &lane), None);
    let lanes_only = LaneCapsReq {
        lanes: vec![LaneId::upstream()],
        ..LaneCapsReq::default()
    };
    assert_eq!(
        missing_caps(&lanes_only, &lane).as_deref(),
        Some("lane in [upstream]")
    );
}

fn kosmickrisp() -> RendererSpec {
    let mut kk = spec("moltenvk-1.4.2");
    kk.id = RendererId::new("kosmickrisp-1.4.363.0").unwrap();
    kk.unix_arch = Some(CpuArch::Arm64);
    kk.icd = Some(RelPath::new("kk/kosmickrisp_icd.json").unwrap());
    kk
}

/// KosmicKrisp's dylib is arm64-only [M INVENTORY #8]: rejected on every x86_64 lane, as a driver
/// and as anything with an arm64 Unix side.
#[test]
fn kosmickrisp_is_rejected_on_x86_64_lanes() {
    for rt in [runtime(SIK), runtime(GCENX), runtime(DAPPER)] {
        let lane = Lane::from(&rt);
        assert_eq!(
            check_vulkan_driver(&kosmickrisp(), &lane),
            Err(RejectReason::UnixArch {
                renderer: CpuArch::Arm64,
                runtime: CpuArch::X86_64
            }),
            "{}",
            rt.artifact.id
        );
        assert_eq!(check_vulkan_driver(&spec("moltenvk-1.4.2"), &lane), Ok(()));

        let drivers = vec![
            kosmickrisp(),
            spec("moltenvk-1.4.2"),
            spec("moltenvk-fork-1.4.3"),
        ];
        let mut winevk = spec("winevulkan");
        winevk.vulkan_driver = Some(wtm_model::VulkanDriverReq {
            candidates: vec![kosmickrisp().id, RendererId::new("moltenvk-1.4.2").unwrap()],
        });
        let picked = resolve_vulkan_driver(&winevk, &drivers, &lane, false).unwrap();
        assert_eq!(picked.unwrap().id.as_str(), "moltenvk-1.4.2");
        winevk.vulkan_driver = Some(wtm_model::VulkanDriverReq {
            candidates: vec![kosmickrisp().id],
        });
        assert_eq!(
            resolve_vulkan_driver(&winevk, &drivers, &lane, true),
            Err(RejectReason::NoVulkanDriver)
        );
        // The experimental fork is skipped unless asked for.
        winevk.vulkan_driver = Some(wtm_model::VulkanDriverReq {
            candidates: vec![RendererId::new("moltenvk-fork-1.4.3").unwrap()],
        });
        assert_eq!(
            resolve_vulkan_driver(&winevk, &drivers, &lane, false),
            Err(RejectReason::NoVulkanDriver)
        );
        assert!(
            resolve_vulkan_driver(&winevk, &drivers, &lane, true)
                .unwrap()
                .is_some()
        );

        // A chain renderer whose Unix side is arm64 is rejected before anything else.
        let mut arm = spec("dxmt-0.80");
        arm.unix_arch = Some(CpuArch::Arm64);
        assert_eq!(
            resolve(&arm, &lane, Some(Bitness::X64)).unwrap_err().key(),
            "unix_arch"
        );
    }
}

/// The catalog's KosmicKrisp SDK artifact (arm64 only) is excluded on every lane, while every
/// artifact a seeded renderer uses passes (§10.3).
#[test]
fn kosmickrisp_sdk_artifact_is_excluded_by_unix_arch() {
    let kk = catalog()
        .renderers
        .artifacts
        .iter()
        .find(|a| a.id.as_str() == "renderer/kosmickrisp-sdk-1.4.363.0")
        .unwrap();
    for rt in [runtime(SIK), runtime(GCENX), runtime(DAPPER)] {
        let lane = Lane::from(&rt);
        assert_eq!(
            check_artifact_arch(kk, &lane),
            Err(RejectReason::UnixArch {
                renderer: CpuArch::Arm64,
                runtime: CpuArch::X86_64
            })
        );
        for r in renderers() {
            let Some(a) = &r.artifact else { continue };
            let entry = catalog()
                .renderers
                .artifacts
                .iter()
                .find(|e| e.id == a.id)
                .unwrap();
            assert_eq!(check_artifact_arch(entry, &lane), Ok(()), "{}", r.id);
        }
    }
}

#[test]
fn catalog_renderers_are_consistent() {
    for r in renderers() {
        assert_eq!(consistency(&r), [], "{}", r.id);
    }
    let mut broken = spec("dxmt-0.80");
    broken.pe_flavours.builtin = None;
    assert_eq!(consistency(&broken).len(), 1);
    let mut wrong_dir = spec("dxmt-0.80");
    wrong_dir.pe_flavours.builtin.as_mut().unwrap().x64 = Some(RelPath::new("v0.80/x64").unwrap());
    assert_eq!(consistency(&wrong_dir).len(), 1);
    let mut wrong_link = spec("dxvk-macos-1.10.3-native");
    if let Some(wtm_model::StrategyRule {
        strategy: InstallStrategy::PrefixLink { links, .. },
        ..
    }) = wrong_link.strategies.first_mut()
    {
        links[0].arch = Bitness::X86;
    }
    assert_eq!(consistency(&wrong_link).len(), 1);
}

/// CCR-0.5-1 route 1: one DXVK renderer on the 20230507 archive, whose builtin flavour is the
/// `builtin-stamp` derived artifact. This is the shape the catalog takes once Core applies it
/// (docs/design/contract-changes.md, WP-1.3a).
pub(crate) fn dxvk_route1() -> RendererSpec {
    let entry: RendererEntry = toml::from_str(
        r#"
id = "dxvk-macos-1.10.3"
kind = "overlay"
artifact = "renderer/dxvk-macos-1.10.3-20230507"
apis = ["d3d10", "d3d11"]
bitness = ["x64", "x86"]
tier = "stable"
vulkan_driver = { candidates = ["moltenvk-1.4.2"] }
pe_flavours = { native = { x64 = "dxvk-macOS-async-v1.10.3-20230507/x64", x86 = "dxvk-macOS-async-v1.10.3-20230507/x32" }, builtin = { x64 = "dxvk/x86_64-windows", x86 = "dxvk/i386-windows", transform = "builtin-stamp" } }
strategies = [
    { when = { cx_prepend = "DXVK" }, strategy = { kind = "env-prepend", var = "DXVK", dir = "dxvk" } },
    { strategy = { kind = "prefix-link", links = [
        { name = "d3d11", arch = "x64", file = "dxvk-macOS-async-v1.10.3-20230507/x64/d3d11.dll" },
        { name = "dxgi", arch = "x64", file = "dxvk-macOS-async-v1.10.3-20230507/x64/dxgi.dll" },
        { name = "d3d10core", arch = "x64", file = "dxvk-macOS-async-v1.10.3-20230507/x64/d3d10core.dll" },
        { name = "d3d11", arch = "x86", file = "dxvk-macOS-async-v1.10.3-20230507/x32/d3d11.dll" },
        { name = "dxgi", arch = "x86", file = "dxvk-macOS-async-v1.10.3-20230507/x32/dxgi.dll" },
        { name = "d3d10core", arch = "x86", file = "dxvk-macOS-async-v1.10.3-20230507/x32/d3d10core.dll" },
    ], overrides = { d3d11 = "n,b", dxgi = "n,b", d3d10core = "n,b" } } },
]
dll_overrides = { d3d11 = "b", d3d10core = "b" }
signatures = ["dxvk-init-failed", "dxvk-device-failed", "dxvk-error"]
"#,
    )
    .unwrap();
    let input = catalog()
        .artifact_ref(entry.artifact.as_ref().unwrap())
        .unwrap();
    entry.to_spec(Some(input))
}

#[test]
fn route1_dxvk_uses_the_derived_flavour_on_sikarugir_and_links_elsewhere() {
    let s = dxvk_route1();
    assert_eq!(consistency(&s), []);
    assert_eq!(builtin_dlls(&s), ["d3d10core", "d3d11"]);

    let sik = runtime(SIK);
    let r = resolve(&s, &Lane::from(&sik), Some(Bitness::X86)).unwrap();
    assert_eq!(
        outcome(&Ok(r.clone())),
        "env-prepend:WINEDLLPATH_DXVK/Builtin"
    );
    let input = r.needs[0].clone();
    let ArtifactNeed::Catalog(input) = input else {
        panic!("{:?}", r.needs)
    };
    assert_eq!(input.id.as_str(), "renderer/dxvk-macos-1.10.3-20230507");
    match r.strategy_root() {
        Some(ArtifactNeed::Derived {
            id,
            transform,
            input: i,
        }) => {
            assert_eq!(id.as_str(), "derived/dxvk-macos-1.10.3-20230507-builtin");
            assert_eq!(transform, BUILTIN_STAMP);
            assert_eq!(i, &input);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        derived_dir_name(&input, BUILTIN_STAMP),
        "builtin-stamp-f67d99d0"
    );

    for rt in [runtime(GCENX), runtime(DAPPER)] {
        let r = resolve(&s, &Lane::from(&rt), Some(Bitness::X64)).unwrap();
        assert_eq!(outcome(&Ok(r.clone())), "prefix-link/Native");
        assert_eq!(r.needs.len(), 1, "no derived artifact for links");
        assert!(matches!(r.strategy_root(), Some(ArtifactNeed::Catalog(_))));
    }
}
