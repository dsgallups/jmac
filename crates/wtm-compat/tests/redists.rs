//! `catalog/redists.toml` (WP-3.4 task 3): it lints clean, carries the slice's set (VC++ 2005–2022
//! x86/x64, DirectX June 2010, .NET Framework, PhysX, XNA 4.0, the Unreal prerequisites), maps the
//! layouts Steam's redist depots use to exactly one entry each, and its registry checks say the
//! right thing about the registries measured on this Mac (`tests/fixtures/*.system.reg`).

use std::collections::BTreeMap;
use std::path::Path;
use wtm_compat::redists::{self, InstallerKind};
use wtm_compat::{Scope, compiled_sources, lint};
use wtm_model::catalog::{Catalog, RedistEntry};
use wtm_model::{Hive, RegCheck, RegData, RegExpect};

fn catalog() -> Catalog {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../catalog");
    wtm_testkit::fixtures::catalog_from_dir(&dir, "2026-11-09.2").expect("catalog/ parses")
}

fn entry<'a>(c: &'a Catalog, id: &str) -> &'a RedistEntry {
    c.redists
        .redists
        .iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("no redist `{id}`"))
}

#[test]
fn the_catalog_lints_clean() {
    let c = catalog();
    assert_eq!(redists::check(&c.redists), Vec::new());
    // And `recipe lint` over a whole root reports it with the recipes.
    let report = lint(&compiled_sources(), Some(&c), Scope::Root);
    assert!(report.problems.is_empty(), "{:#?}", report.problems);
}

#[test]
fn lint_of_a_root_reports_the_redists_file() {
    let mut c = catalog();
    c.redists.redists[0].done_if.clear();
    let root = lint(&compiled_sources(), Some(&c), Scope::Root);
    assert!(
        root.problems
            .iter()
            .any(|p| p.file == "catalog/redists.toml" && p.is_error()),
        "{:#?}",
        root.problems
    );
    // A part (one file, one directory) is about recipes only.
    let part = lint(&compiled_sources()[..1], Some(&c), Scope::Part);
    assert!(
        !part
            .problems
            .iter()
            .any(|p| p.file == "catalog/redists.toml")
    );
}

/// MILESTONES WP-3.4 task 3: each with silent arguments and a registry `done_if` check.
#[test]
fn the_slice_set_is_catalogued() {
    let c = catalog();
    let mut want: Vec<String> = Vec::new();
    for year in [2005, 2008, 2010, 2012, 2013, 2022] {
        for arch in ["x86", "x64"] {
            want.push(format!("vcrun{year}-{arch}"));
        }
    }
    for id in [
        "directx-jun2010",
        "directx-legacy",
        "xna30",
        "xna31",
        "dotnet35",
        "dotnet40",
        "dotnet452",
        "dotnet462",
        "dotnet472",
        "dotnet48",
        "physx",
        "physx-legacy",
        "xna40",
        "ue4-prereqs-x64",
        "ue4-prereqs-x86",
        "ue5-prereqs-x64",
    ] {
        want.push(id.to_owned());
    }
    let mut have: Vec<String> = c.redists.redists.iter().map(|r| r.id.clone()).collect();
    have.sort();
    want.sort();
    assert_eq!(have, want);
    for r in &c.redists.redists {
        assert!(!r.args.is_empty(), "{}: silent arguments", r.id);
        assert!(!r.done_if.is_empty(), "{}: a registry check", r.id);
        assert!(
            redists::entry_kind(r).is_some(),
            "{}: one installer kind",
            r.id
        );
    }
    assert_eq!(entry(&c, "directx-jun2010").args, ["/silent"]);
    assert_eq!(
        entry(&c, "vcrun2022-x64").args,
        ["/install", "/quiet", "/norestart"]
    );
    // .NET and XNA never run over wine-mono; the native runtimes do.
    for r in &c.redists.redists {
        let never = r.id.starts_with("dotnet") || r.id.starts_with("xna");
        assert_eq!(r.allow, !never, "{}", r.id);
    }
    // No entry names a winetricks verb that has not run on macOS (the lint refuses it).
    for r in &c.redists.redists {
        if let Some(v) = &r.winetricks {
            assert!(
                c.winetricks.verb(v).is_some_and(|w| w.macos_tested),
                "{}",
                r.id
            );
        }
    }
    assert_eq!(
        redists::entry_kind(entry(&c, "xna40")),
        Some(InstallerKind::Msi)
    );
    assert_eq!(
        redists::entry_kind(entry(&c, "physx-legacy")),
        Some(InstallerKind::Msi)
    );
    assert_eq!(
        redists::entry_kind(entry(&c, "physx")),
        Some(InstallerKind::Exe)
    );
}

/// The `_CommonRedist/` layouts of Steam's redist depots (and the folder names games use for
/// them) each map to exactly one entry, the one the scan picks; other installers stay unknown.
#[test]
fn steam_layouts_map_to_exactly_one_entry() {
    let c = catalog();
    let cases: &[(&str, Option<&str>)] = &[
        ("vcredist/2005/vcredist_x86.EXE", Some("vcrun2005-x86")),
        ("vcredist/2005/vcredist_x64.EXE", Some("vcrun2005-x64")),
        ("vcredist/2008/vcredist_x86.exe", Some("vcrun2008-x86")),
        ("vcredist/2008/vcredist_x64.exe", Some("vcrun2008-x64")),
        ("vcredist/2010/vcredist_x86.exe", Some("vcrun2010-x86")),
        ("vcredist/2010/vcredist_x64.exe", Some("vcrun2010-x64")),
        ("vcredist/2012/vcredist_x86.exe", Some("vcrun2012-x86")),
        ("vcredist/2012/vcredist_x64.exe", Some("vcrun2012-x64")),
        ("vcredist/2013/vcredist_x86.exe", Some("vcrun2013-x86")),
        ("vcredist/2013/vcredist_x64.exe", Some("vcrun2013-x64")),
        ("vcredist/2015/vc_redist.x86.exe", Some("vcrun2022-x86")),
        ("vcredist/2015/vc_redist.x64.exe", Some("vcrun2022-x64")),
        ("vcredist/2017/vc_redist.x64.exe", Some("vcrun2022-x64")),
        ("vcredist/2019/VC_redist.x86.exe", Some("vcrun2022-x86")),
        ("vcredist/2022/VC_redist.x64.exe", Some("vcrun2022-x64")),
        ("DirectX/Jun2010/DXSETUP.exe", Some("directx-jun2010")),
        ("DotNet/4.8/ndp48-x86-x64-allos-enu.exe", Some("dotnet48")),
        ("DotNet/4.8/ndp48-web.exe", Some("dotnet48")),
        (
            "DotNet/4.7.2/NDP472-KB4054530-x86-x64-AllOS-ENU.exe",
            Some("dotnet472"),
        ),
        (
            "DotNet/4.6.2/NDP462-KB3151800-x86-x64-AllOS-ENU.exe",
            Some("dotnet462"),
        ),
        (
            "DotNet/4.5.2/NDP452-KB2901907-x86-x64-AllOS-ENU.exe",
            Some("dotnet452"),
        ),
        ("DotNet/4.0/dotNetFx40_Full_x86_x64.exe", Some("dotnet40")),
        ("DotNet/4.0/dotNetFx40_Client_x86_x64.exe", Some("dotnet40")),
        ("DotNet/3.5/dotnetfx35.exe", Some("dotnet35")),
        ("XNA/4.0/xnafx40_redist.msi", Some("xna40")),
        (
            "PhysX/9.13.0604/PhysX-9.13.0604-SystemSoftware-Legacy.msi",
            Some("physx-legacy"),
        ),
        (
            "PhysX/9.12.1031/PhysX-9.12.1031-SystemSoftware.msi",
            Some("physx-legacy"),
        ),
        (
            "PhysX/9.19.0218/PhysX_9.19.0218_SystemSoftware.exe",
            Some("physx"),
        ),
        // WP-4.3 (contract-changes "WP-3.4" item 6): XNA 3.x and the older DirectX folders have
        // entries now; OpenAL's waits (contract-changes "M4: WP-4.3" item 4).
        ("OpenAL/2.0.7.0/oalinst.exe", None),
        ("XNA/3.1/xnafx31_redist.msi", Some("xna31")),
        ("XNA/3.0/xnafx30_redist.msi", Some("xna30")),
        ("DirectX/Aug2009/DXSETUP.exe", Some("directx-legacy")),
        ("DirectX/Mar2008/DXSETUP.exe", Some("directx-legacy")),
        ("DirectX/Feb2006/DXSETUP.exe", Some("directx-legacy")),
        // Known to be unknown, so the game page says "Needs: <file>".
        ("DirectX/Oct2005/DXSETUP.exe", None),
        ("vcredist/2013/x/vcredist_x64.exe", None),
        // Not installers: the scan lists only .exe and .msi files it does not know.
        ("DirectX/Jun2010/Apr2005_d3dx9_25_x64.cab", None),
    ];
    for (rel, want) in cases {
        let hits: Vec<&str> = redists::matching(&c.redists.redists, rel)
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        match want {
            Some(id) => assert_eq!(hits, [*id], "{rel}"),
            None => assert!(hits.is_empty(), "{rel}: {hits:?}"),
        }
    }
}

/// Processes `installscript.vdf` runs from outside `_CommonRedist/` match by file name: each
/// listed name names one entry, and the names 2005–2013 share are listed nowhere.
#[test]
fn installscript_names_map_to_one_entry() {
    let c = catalog();
    let r = &c.redists.redists;
    for (name, id) in [
        ("UE4PrereqSetup_x64.exe", "ue4-prereqs-x64"),
        ("ue4prereqsetup_x86.exe", "ue4-prereqs-x86"),
        ("UEPrereqSetup_x64.exe", "ue5-prereqs-x64"),
        ("DXSETUP.exe", "directx-jun2010"),
        ("VC_redist.x64.exe", "vcrun2022-x64"),
        ("vc_redist.x86.exe", "vcrun2022-x86"),
        ("ndp48-x86-x64-allos-enu.exe", "dotnet48"),
        ("xnafx40_redist.msi", "xna40"),
    ] {
        let hits: Vec<&str> = redists::by_installscript(r, name)
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(hits, [id], "{name}");
    }
    for shared in ["vcredist_x86.exe", "vcredist_x64.exe", "oalinst.exe"] {
        assert!(redists::by_installscript(r, shared).is_empty(), "{shared}");
    }
}

// --- The registry checks against the registries measured on this Mac -------------------------

/// A Wine text hive (`system.reg`): `[Key\\Path] <time>` headers and `"name"=<data>` lines.
/// Keys and value names compare case-insensitively, as `reg query` does.
struct WineHive(BTreeMap<String, BTreeMap<String, Option<RegData>>>);

impl WineHive {
    fn parse(text: &str) -> WineHive {
        let mut keys: BTreeMap<String, BTreeMap<String, Option<RegData>>> = BTreeMap::new();
        let mut cur: Option<String> = None;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix('[') {
                let key = rest.split_once(']').expect("a key header").0;
                let key = key.replace("\\\\", "\\").to_ascii_lowercase();
                keys.entry(key.clone()).or_default();
                cur = Some(key);
                continue;
            }
            let Some(key) = &cur else { continue };
            let (name, data) = if let Some(rest) = line.strip_prefix("@=") {
                (String::new(), rest)
            } else if let Some(rest) = line.strip_prefix('"') {
                let (name, data) = rest.split_once("\"=").expect("a value line");
                (name.to_ascii_lowercase(), data)
            } else {
                continue;
            };
            // Binary, expandable and multi strings are present but not compared here.
            let parsed = match data.strip_prefix("dword:") {
                Some(hex) => Some(RegData::Dword(u32::from_str_radix(hex, 16).expect("dword"))),
                None => data
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .map(|s| RegData::Sz(s.replace("\\\\", "\\"))),
            };
            keys.get_mut(key).expect("current key").insert(name, parsed);
        }
        WineHive(keys)
    }

    fn fixture(name: &str) -> WineHive {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        WineHive::parse(&std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{name}: {e}")))
    }

    /// Whether `c` passes (`reg query` semantics; only the machine hive is measured here).
    fn passes(&self, c: &RegCheck) -> bool {
        assert_eq!(c.hive, Hive::System, "the fixtures are system.reg excerpts");
        let value = self
            .0
            .get(&c.key.to_ascii_lowercase())
            .and_then(|k| k.get(&c.value.to_ascii_lowercase()));
        match (&c.expect, value) {
            (RegExpect::Exists, v) => v.is_some(),
            (RegExpect::Absent, v) => v.is_none(),
            (RegExpect::Equals(want), Some(Some(have))) => want == have,
            (RegExpect::Equals(_), _) => false,
            (RegExpect::NonZero, Some(Some(RegData::Dword(n)))) => *n != 0,
            (RegExpect::NonZero, Some(Some(RegData::Qword(n)))) => *n != 0,
            (RegExpect::NonZero, _) => false,
        }
    }

    /// Whether `e`'s step would be skipped in this prefix (every check passes).
    fn done(&self, e: &RedistEntry) -> bool {
        e.done_if.iter().all(|c| self.passes(c))
    }
}

/// A product template (`tmpl-67e29fb3-r2`, Sikarugir 11.0_1): Wine registers the v14 Visual C++
/// runtime, so its steps (and the Unreal prerequisites) are skipped; DirectX's `Version` is there
/// too but says nothing about June 2010, so DXSETUP runs; the template has no wine-mono support
/// package, so the .NET and XNA checks fail ("Needs: …", contract-changes WP-3.4).
#[test]
fn checks_on_the_measured_product_template() {
    let c = catalog();
    let hive = WineHive::fixture("tmpl-67e29fb3-r2.system.reg");
    let done: Vec<&str> = c
        .redists
        .redists
        .iter()
        .filter(|e| hive.done(e))
        .map(|e| e.id.as_str())
        .collect();
    assert_eq!(
        done,
        [
            "vcrun2022-x64",
            "vcrun2022-x86",
            "ue4-prereqs-x64",
            "ue4-prereqs-x86",
            "ue5-prereqs-x64"
        ]
    );
    // DirectX's version key exists in the prefix, but the check is not on it.
    assert!(hive.passes(&RegCheck {
        hive: Hive::System,
        key: r"Software\Wow6432Node\Microsoft\DirectX".into(),
        value: "Version".into(),
        expect: RegExpect::Equals(RegData::Sz("4.09.00.0904".into())),
    }));
    assert!(!hive.done(entry(&c, "directx-jun2010")));
}

/// A prefix with wine-mono 10.4.1's support package: every .NET and the XNA check pass, so those
/// steps are skipped, and an MSI uninstall entry carries `WindowsInstaller` = 1 as the VC++
/// 2005/2008 checks expect of their products.
#[test]
fn checks_on_a_prefix_with_the_wine_mono_support_package() {
    let c = catalog();
    let hive = WineHive::fixture("wine-mono-10.4.1.system.reg");
    for id in [
        "dotnet35",
        "dotnet40",
        "dotnet452",
        "dotnet462",
        "dotnet472",
        "dotnet48",
        "xna40",
        "vcrun2022-x64",
        "vcrun2022-x86",
    ] {
        assert!(hive.done(entry(&c, id)), "{id}");
    }
    for id in [
        "vcrun2005-x86",
        "vcrun2008-x64",
        "vcrun2013-x64",
        "directx-jun2010",
        "physx",
    ] {
        assert!(!hive.done(entry(&c, id)), "{id}");
    }
    let shape = &entry(&c, "vcrun2008-x86").done_if[0];
    let mono = RegCheck {
        key: r"Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Uninstall\{0591009C-75D7-5F33-B5DF-4F47111155EC}".into(),
        ..shape.clone()
    };
    assert!(hive.passes(&mono), "Wine's msi writes WindowsInstaller = 1");
}
