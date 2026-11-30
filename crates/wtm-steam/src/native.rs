//! Native macOS Steam, read-only (ARCHITECTURE §12.2 step 1, §12.3): which titles native Steam
//! has installed (Mac titles play there, `open steam://run/<id>`), and offline platform hints.
//!
//! Only three kinds of file are ever opened, and only for reading:
//! `steamapps/libraryfolders.vdf` (the library folders), `<folder>/steamapps/appmanifest_*.acf`
//! (what is installed) and `appcache/appinfo.vdf` (offline hints: `common/oslist`). Never
//! `config/config.vdf`, `loginusers.vdf`, `local.vdf`, `localconfig.vdf`, `userdata/`, token or
//! ticket files (§12.1): [`NativeSteam`] has no way to name them.
//!
//! The root is native Steam's data folder (`~/Library/Application Support/Steam`). The core
//! decides whether to look at all (production data roots only, or a root a developer names), so
//! a scratch data root never reads the user's real Steam files.

use crate::acf::AppManifest;
use crate::pics::parse_oslist;
use crate::vdf;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use wtm_model::{CoreError, Platform};

/// `appinfo.vdf` larger than this is not read (an offline hint is not worth the memory).
pub const MAX_APPINFO_BYTES: u64 = 512 * 1024 * 1024;

/// `~/Library/Application Support/Steam` for `home`.
pub fn default_root(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Steam")
}

/// A title native Steam has installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeInstall {
    pub appid: u32,
    pub name: String,
    /// The library folder (`…/Steam` or another folder of `libraryfolders.vdf`).
    pub library: PathBuf,
}

/// Native Steam's data folder.
#[derive(Debug, Clone)]
pub struct NativeSteam {
    root: PathBuf,
}

impl NativeSteam {
    /// `None` when native Steam is not installed there (no `steamapps/`).
    pub fn at(root: impl Into<PathBuf>) -> Option<NativeSteam> {
        let root = root.into();
        root.join("steamapps")
            .is_dir()
            .then_some(NativeSteam { root })
    }

    /// The library folders: the root first, then `libraryfolders.vdf`'s `path` values that exist.
    pub fn libraries(&self) -> Vec<PathBuf> {
        let mut out = vec![self.root.clone()];
        let file = self.root.join("steamapps/libraryfolders.vdf");
        let Ok(text) = std::fs::read_to_string(&file) else {
            return out;
        };
        let Ok(doc) = vdf::parse_text(&text) else {
            tracing::debug!(path = %file.display(), "native libraryfolders.vdf is not readable");
            return out;
        };
        let top = doc
            .obj("libraryfolders")
            .or_else(|| doc.obj("LibraryFolders"))
            .unwrap_or(&doc);
        for (_, v) in top.entries() {
            // 2021+: "0" { "path" "…" "apps" { … } }; older: "1" "…".
            let path = match v.as_obj() {
                Some(o) => o.str("path").map(|p| p.into_owned()),
                None => v.as_str().map(|p| p.into_owned()),
            };
            let Some(p) = path.map(PathBuf::from) else {
                continue;
            };
            if p.is_absolute() && p.join("steamapps").is_dir() && !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }

    /// Fully installed titles across the library folders (the first folder wins per app).
    pub fn installed(&self) -> BTreeMap<u32, NativeInstall> {
        let mut out = BTreeMap::new();
        for lib in self.libraries() {
            let (manifests, _) = AppManifest::scan(&lib.join("steamapps"));
            for m in manifests.into_iter().filter(AppManifest::is_installed) {
                out.entry(m.appid).or_insert_with(|| NativeInstall {
                    appid: m.appid,
                    name: m.name.clone(),
                    library: lib.clone(),
                });
            }
        }
        out
    }

    /// `common/oslist` of `appids` from native Steam's `appinfo.vdf` (offline hints only; PICS
    /// and the store are the source of truth). Empty when the file is missing or too large.
    pub fn platform_hints(
        &self,
        appids: &BTreeSet<u32>,
    ) -> Result<BTreeMap<u32, Vec<Platform>>, CoreError> {
        let file = self.root.join("appcache/appinfo.vdf");
        let Ok(md) = std::fs::metadata(&file) else {
            return Ok(BTreeMap::new());
        };
        if md.len() > MAX_APPINFO_BYTES {
            return Ok(BTreeMap::new());
        }
        let bytes = std::fs::read(&file).map_err(|e| {
            CoreError::internal("cannot read native Steam's app cache").with_detail(e.to_string())
        })?;
        let parsed = vdf::parse_appinfo(&bytes).map_err(CoreError::from)?;
        Ok(parsed
            .apps
            .iter()
            .filter(|a| appids.contains(&a.appid))
            .filter_map(|a| {
                let os = a.appinfo()?.path_str(&["common", "oslist"])?;
                Some((a.appid, parse_oslist(&os)))
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vdf::{APPINFO_V41, Obj, build_appinfo};

    fn acf(dir: &Path, appid: u32, name: &str, flags: u32) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join(format!("appmanifest_{appid}.acf")),
            format!(
                "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"installdir\"\t\t\"{name}\"\n\t\"buildid\"\t\t\"1\"\n\t\"InstalledDepots\"\n\t{{\n\t\t\"{}\"\n\t\t{{\n\t\t\t\"manifest\"\t\t\"1\"\n\t\t\t\"size\"\t\t\"1\"\n\t\t}}\n\t}}\n}}\n",
                appid + 1
            ),
        )
        .unwrap();
    }

    #[test]
    fn native_steam_lists_installed_titles_across_library_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Steam");
        let other = tmp.path().join("External/SteamLibrary");
        acf(&root.join("steamapps"), 620, "Portal 2", 4);
        acf(&root.join("steamapps"), 70, "Half-Life", 6); // update pending: still installed
        acf(&root.join("steamapps"), 99, "Half Done", 1026); // never finished
        acf(&other.join("steamapps"), 400, "Portal", 4);
        acf(&other.join("steamapps"), 620, "Portal 2 copy", 4);
        std::fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"2\"\n\t{{\n\t\t\"path\"\t\t\"/nonexistent/lib\"\n\t}}\n}}\n",
                root.display(),
                other.display()
            ),
        )
        .unwrap();
        // A file native Steam keeps that wintomac must never read: it is not touched.
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config/config.vdf"), "secret").unwrap();

        let n = NativeSteam::at(&root).unwrap();
        assert_eq!(n.libraries(), vec![root.clone(), other.clone()]);
        let i = n.installed();
        assert_eq!(i.keys().copied().collect::<Vec<_>>(), [70, 400, 620]);
        assert_eq!(i[&620].library, root, "the first folder wins");
        assert_eq!(i[&400].name, "Portal");
        assert!(NativeSteam::at(tmp.path().join("none")).is_none());
    }

    #[test]
    fn native_steam_reads_platform_hints_from_appinfo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Steam");
        std::fs::create_dir_all(root.join("steamapps")).unwrap();
        let n = NativeSteam::at(&root).unwrap();
        let want: BTreeSet<u32> = [620, 588_430].into();
        assert!(n.platform_hints(&want).unwrap().is_empty(), "no app cache");
        let app = |os: &str| {
            Obj::new().with(
                "appinfo",
                Obj::new().with("common", Obj::new().with("oslist", os)),
            )
        };
        let img = build_appinfo(
            APPINFO_V41,
            &[
                (620, 1, app("windows,macos,linux")),
                (588_430, 1, app("windows")),
                (10, 1, app("windows")),
            ],
        );
        std::fs::create_dir_all(root.join("appcache")).unwrap();
        std::fs::write(root.join("appcache/appinfo.vdf"), img).unwrap();
        let h = n.platform_hints(&want).unwrap();
        assert_eq!(
            h[&620],
            [Platform::MacOs, Platform::Windows, Platform::Linux]
        );
        assert_eq!(h[&588_430], [Platform::Windows]);
        assert!(!h.contains_key(&10), "only the apps asked for");
        std::fs::write(root.join("appcache/appinfo.vdf"), b"junk").unwrap();
        assert!(n.platform_hints(&want).is_err());
    }
}
