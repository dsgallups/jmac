//! `InstallSpec`: everything the install transaction needs to know about one catalog artifact,
//! taken from the catalog (§6) so the transaction itself never reads catalog files.

use crate::archive::Limits;
use std::collections::BTreeSet;
use wtm_model::catalog::{ArchiveFormat, ArchiveSpec, ArtifactEntry, Catalog, ProvenanceEntry};
use wtm_model::{
    ArtifactId, ArtifactKind, ArtifactRef, Bytes, CatalogRev, CpuArch, Digest, InstallStrategy,
    MacVersion, Provenance, RelPath,
};
use wtm_store::Requires;

/// Where the artifact's catalog entry lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatalogFile {
    Runtimes,
    Renderers,
    Components,
    Testgames,
}

/// One downloadable catalog artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallSpec {
    pub artifact: ArtifactRef,
    pub archive: ArchiveSpec,
    pub provenance: Provenance,
    pub file: CatalogFile,
    pub unix_arch: Option<CpuArch>,
    /// The file to run (components).
    pub entry: Option<RelPath>,
    /// Part of "Install the game engine" (§8.3).
    pub onboarding: bool,
    /// Experimental: fetched on the user's opt-in only (§10.2).
    pub user_fetched: bool,
    pub min_macos: Option<MacVersion>,
    pub catalog_rev: Option<CatalogRev>,
    /// Step 6: paths the extracted tree must contain, with what each one is.
    pub required: Vec<(String, RelPath)>,
    /// Step 6: binaries whose Mach-O architecture must be the catalog's `unix_arch`.
    pub macho: Vec<(RelPath, CpuArch)>,
}

impl InstallSpec {
    pub fn kind(&self) -> ArtifactKind {
        self.artifact.id.kind()
    }

    pub fn id(&self) -> &ArtifactId {
        &self.artifact.id
    }

    pub fn sha256(&self) -> &Digest {
        &self.artifact.sha256
    }

    /// §5 "Storage" preflight for an artifact: archive + 1.2 × unpacked.
    pub fn estimate(&self) -> Bytes {
        let unpacked = self
            .archive
            .unpacked_size
            .unwrap_or(self.archive.size.saturating_mul(4));
        Bytes(
            self.archive
                .size
                .saturating_add(unpacked.saturating_add(unpacked / 5)),
        )
    }

    /// The pre-scan limits (§8.1 step 4).
    pub fn limits(&self) -> Limits {
        Limits::for_archive(self.archive.size, self.archive.unpacked_size)
    }

    /// The name a `file` artifact gets inside its tree: its `entry`, else the last segment of its
    /// first URL.
    pub fn file_name(&self) -> String {
        if let Some(e) = &self.entry {
            return e.file_name().to_owned();
        }
        self.archive
            .urls
            .first()
            .and_then(|u| u.split(['?', '#']).next())
            .and_then(|u| u.rsplit('/').next())
            .filter(|n| !n.is_empty() && *n != "." && *n != "..")
            .unwrap_or("artifact")
            .to_owned()
    }

    /// Whether `import-local` installs this artifact (and not only keeps its archive): the
    /// onboarding set and the components. Runtimes and renderers outside the onboarding set are
    /// installed on demand (§8.2, §8.3), and experimental ones only on the user's opt-in (§10.2).
    pub fn installed_by_import(&self) -> bool {
        !self.user_fetched && (self.onboarding || self.file == CatalogFile::Components)
    }

    fn from_entry(c: &Catalog, file: CatalogFile, a: &ArtifactEntry) -> InstallSpec {
        let mut s = base(c, file, a.artifact_ref(), &a.archive, &a.provenance);
        s.unix_arch = a.unix_arch;
        s.entry = a.entry.clone();
        s.onboarding = a.onboarding;
        if let Some(e) = &a.entry {
            s.required.push(("entry".into(), e.clone()));
            if let Some(arch) = a.unix_arch
                && a.archive.format != ArchiveFormat::File
            {
                s.macho.push((e.clone(), arch));
            }
        }
        s
    }

    /// The spec of catalog artifact `id`.
    pub fn from_catalog(c: &Catalog, id: &ArtifactId) -> Option<InstallSpec> {
        InstallSpec::all(c).into_iter().find(|s| s.id() == id)
    }

    /// Every downloadable artifact of the catalog (runtimes, renderer archives, components, test
    /// games), with the paths step 6 checks: runtime layouts (and their Mach-O arch), requirement
    /// subpaths in the provider, renderer strategy and PE-flavour dirs, ICDs, `{root}/` env paths,
    /// link targets and their config files (cnc-ddraw's `ddraw.ini`) and component entries. Build inputs (`build_input = true`, M4 contracts A13)
    /// are never installed on a Mac, so they get no spec.
    pub fn all(c: &Catalog) -> Vec<InstallSpec> {
        let mut out = Vec::new();
        for r in &c.runtimes.runtimes {
            let mut s = base(
                c,
                CatalogFile::Runtimes,
                r.artifact_ref(),
                &r.archive,
                &r.provenance,
            );
            s.unix_arch = Some(r.unix_arch);
            s.onboarding = r.onboarding;
            s.min_macos = Some(r.min_macos);
            let l = &r.layout;
            for (what, p) in [
                ("bin", &l.bin),
                ("loader", &l.loader),
                ("ntdll", &l.ntdll),
                ("wineserver", &l.wineserver),
                ("lib_wine", &l.lib_wine),
            ] {
                s.required.push((what.into(), l.root.join(p)));
            }
            for p in [&l.loader, &l.ntdll, &l.wineserver] {
                s.macho.push((l.root.join(p), r.unix_arch));
            }
            out.push(s);
        }
        for (file, list) in [
            (CatalogFile::Renderers, &c.renderers.artifacts),
            (CatalogFile::Components, &c.components.components),
            (CatalogFile::Testgames, &c.testgames.artifacts),
        ] {
            for a in list.iter().filter(|a| !a.build_input) {
                out.push(InstallSpec::from_entry(c, file, a));
            }
        }
        // Paths other entries name inside these artifacts.
        for r in &c.runtimes.runtimes {
            for req in &r.requires {
                if let Some(s) = out.iter_mut().find(|s| s.id() == &req.artifact) {
                    for sub in std::iter::once(&req.subpath).chain(&req.extra_subpaths) {
                        s.required
                            .push((format!("{} requirement", r.id), sub.clone()));
                    }
                }
            }
        }
        for r in &c.renderers.renderers {
            let Some(a) = &r.artifact else { continue };
            let Some(s) = out.iter_mut().find(|s| s.id() == a) else {
                continue;
            };
            let what = |w: &str| format!("{} {w}", r.id);
            for rule in &r.strategies {
                match &rule.strategy {
                    InstallStrategy::EnvPrepend { dir, .. } => {
                        s.required.push((what("env-prepend dir"), dir.clone()));
                    }
                    InstallStrategy::AddOnlyPath { dir } => {
                        s.required.push((what("add-only dir"), dir.clone()));
                    }
                    InstallStrategy::PrefixLink { links, .. } => {
                        for l in links {
                            s.required.push((what("link target"), l.file.clone()));
                            if let Some(c) = &l.config {
                                s.required.push((what("link config"), c.file.clone()));
                            }
                        }
                    }
                    InstallStrategy::RuntimeClone { .. } | InstallStrategy::EnvOnly {} => {}
                }
            }
            for dirs in [&r.pe_flavours.builtin, &r.pe_flavours.native]
                .into_iter()
                .flatten()
            {
                for d in [&dirs.x64, &dirs.x86].into_iter().flatten() {
                    s.required.push((what("PE flavour dir"), d.clone()));
                }
            }
            if let Some(icd) = &r.icd {
                s.required.push((what("icd"), icd.clone()));
            }
            for e in &r.env {
                for part in e.value.split(':') {
                    if let Some(rel) = part.strip_prefix("{root}/")
                        && let Ok(rel) = RelPath::new(rel)
                    {
                        s.required.push((what("env path"), rel));
                    }
                }
            }
        }
        for s in &mut out {
            s.required.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
            s.required.dedup_by(|a, b| a.1 == b.1);
        }
        out
    }
}

fn base(
    c: &Catalog,
    file: CatalogFile,
    artifact: ArtifactRef,
    archive: &ArchiveSpec,
    p: &ProvenanceEntry,
) -> InstallSpec {
    InstallSpec {
        artifact,
        archive: archive.clone(),
        provenance: Provenance {
            urls: archive.urls.clone(),
            verification: archive.verification,
            first_seen: archive.first_seen.clone(),
            licence: p.licence.clone(),
            source: p.source.clone(),
            redistributable: p.redistributable,
        },
        file,
        unix_arch: None,
        entry: None,
        onboarding: false,
        user_fetched: p.user_fetched,
        min_macos: None,
        catalog_rev: Some(c.rev.clone()),
        required: Vec::new(),
        macho: Vec::new(),
    }
}

/// Which artifacts each catalog runtime requires (its dylib providers), for referents and GC.
pub fn requires(c: &Catalog) -> Requires {
    c.runtimes
        .runtimes
        .iter()
        .map(|r| {
            (
                r.id.clone(),
                r.requires.iter().map(|q| q.artifact.clone()).collect(),
            )
        })
        .collect()
}

/// Every `(id, sha256)` the catalog pins (GC keeps them).
pub fn pins(c: &Catalog) -> BTreeSet<(ArtifactId, Digest)> {
    InstallSpec::all(c)
        .into_iter()
        .map(|s| (s.artifact.id, s.artifact.sha256))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The repository's catalog, parsed the way `wtm-catalog` does (without depending on it).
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

    #[test]
    fn every_catalog_archive_gets_a_spec_with_its_checks() {
        let c = repo_catalog();
        let all = InstallSpec::all(&c);
        assert_eq!(
            all.len(),
            c.runtimes.runtimes.len()
                + c.renderers.artifacts.len()
                + c.components
                    .components
                    .iter()
                    .filter(|a| !a.build_input)
                    .count()
                + c.testgames.artifacts.len()
        );
        let get = |id: &str| InstallSpec::from_catalog(&c, &ArtifactId::new(id).unwrap()).unwrap();
        let sik = get("runtime/sikarugir-11.0_1");
        let req: Vec<&str> = sik.required.iter().map(|(_, p)| p.as_str()).collect();
        assert!(
            req.contains(&"wswine.bundle/lib/wine/x86_64-unix/wine"),
            "{req:?}"
        );
        assert_eq!(sik.macho.len(), 3);
        assert!(sik.macho.iter().all(|(_, a)| *a == CpuArch::X86_64));
        let gcenx = get("runtime/gcenx-wine-devel-11.21");
        assert!(gcenx.required.iter().any(|(w, p)| w.contains("requirement")
            && p.as_str()
                == "Wine Devel.app/Contents/Resources/wine/lib/GStreamer.framework/Libraries"));
        let dd = get("component/depotdownloader-3.4.0");
        assert_eq!(
            dd.macho,
            [(RelPath::new("DepotDownloader").unwrap(), CpuArch::Arm64)]
        );
        let setup = get("component/steamsetup-20240520");
        assert_eq!(setup.file_name(), "SteamSetup.exe");
        assert!(setup.macho.is_empty(), "a PE file has no Mach-O check");
        let mvk = get("renderer/moltenvk-1.4.2");
        assert!(
            mvk.required
                .iter()
                .any(|(w, p)| w.contains("icd") && p.as_str().ends_with("MoltenVK_icd.json")),
            "{:?}",
            mvk.required
        );
        // cnc-ddraw's `ddraw.ini` is read from the store for the prefix's copy (`PrefixOp::Seed`).
        let cncd = get("renderer/cnc-ddraw-7.1.0.0");
        let cncd: Vec<(&str, &str)> = cncd
            .required
            .iter()
            .map(|(w, p)| (w.as_str(), p.as_str()))
            .collect();
        assert_eq!(
            cncd,
            [
                ("cnc-ddraw-7.1.0.0 link target", "ddraw.dll"),
                ("cnc-ddraw-7.1.0.0 link config", "ddraw.ini")
            ]
        );
        // The estimate covers the archive plus 1.2 × unpacked.
        assert_eq!(
            sik.estimate().0,
            167_322_744 + 766_115_662 + 766_115_662 / 5
        );
        assert_eq!(sik.limits().max_total, 766_115_662 + 766_115_662 / 2);
    }

    #[test]
    fn import_installs_the_onboarding_set_and_the_components() {
        let c = repo_catalog();
        let mut by_import: Vec<String> = InstallSpec::all(&c)
            .into_iter()
            .filter(InstallSpec::installed_by_import)
            .map(|s| s.artifact.id.to_string())
            .collect();
        by_import.sort();
        let mut want: Vec<String> = c
            .onboarding_set()
            .into_iter()
            .map(|i| i.to_string())
            .collect();
        want.extend(
            c.components
                .components
                .iter()
                .filter(|a| !a.build_input)
                .map(|a| a.id.to_string()),
        );
        want.sort();
        // SteamSetup is both: a component in the onboarding set.
        want.dedup();
        assert_eq!(by_import, want);
        assert_eq!(c.onboarding_set().len(), 9);
        assert!(
            !by_import
                .iter()
                .any(|i| i.contains("dappermint") || i.contains("vkd3d"))
        );
        let r = requires(&c);
        assert_eq!(
            r[&ArtifactId::new("runtime/sikarugir-11.0_1").unwrap()],
            [ArtifactId::new("runtime/gcenx-wine-devel-11.21").unwrap()]
        );
        assert_eq!(pins(&c).len(), InstallSpec::all(&c).len());
    }
}
