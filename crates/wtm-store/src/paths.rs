//! `Paths`: every root of the data layout in ARCHITECTURE §5, computed from the data root.
//!
//! Resolving creates nothing; the store creates directories when it first writes. The data root
//! itself is resolved by [`resolve`] with the rules of §5 (`WINTOMAC_HOME` overrides all; debug
//! builds use `$DEV/home`; release builds the production root), the same rules as the core's
//! `wiring::DataRoot` (contract-changes WP-0.3 item 9: Core may switch to this module).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use wtm_model::{ArtifactKind, ArtifactRef, GameId, PrefixId, TemplateId};

/// Which data root is in use (§5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataKind {
    /// `~/Library/Application Support/jmac`: logs in `~/Library/Logs/jmac`, export state
    /// in `~/Library/Application Support/jmac-exports`.
    Production,
    /// `$DEV/home` (debug builds).
    Dev,
    /// `WINTOMAC_HOME` (integration tests: `$DEV/it/<run>`).
    Custom,
}

/// Why a data root could not be resolved.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathsError {
    #[error("{0} is not set")]
    Unset(&'static str),
    #[error("{0} starts with a literal '~'; write $HOME instead")]
    Tilde(&'static str),
    #[error("{0} must be an absolute path")]
    Relative(&'static str),
}

/// Resolves the data root from `env` (`HOME`, `WINTOMAC_HOME`); `debug` picks the dev default.
/// A literal `~` (a quoted `"~/…"` that never expanded) is refused (CLAUDE.md hard rule 5).
pub fn resolve(
    env: impl Fn(&str) -> Option<OsString>,
    debug: bool,
) -> Result<(PathBuf, DataKind, PathBuf), PathsError> {
    let home = env("HOME").filter(|v| !v.is_empty());
    if let Some(custom) = env("WINTOMAC_HOME").filter(|v| !v.is_empty()) {
        let data = absolute("WINTOMAC_HOME", PathBuf::from(custom))?;
        let home = match home {
            Some(h) => absolute("HOME", PathBuf::from(h))?,
            None => PathBuf::from("/"),
        };
        return Ok((data, DataKind::Custom, home));
    }
    let home = absolute(
        "HOME",
        PathBuf::from(home.ok_or(PathsError::Unset("HOME"))?),
    )?;
    let support = home.join("Library/Application Support");
    Ok(if debug {
        (support.join("wintomac-dev/home"), DataKind::Dev, home)
    } else {
        (support.join("jmac"), DataKind::Production, home)
    })
}

fn absolute(var: &'static str, p: PathBuf) -> Result<PathBuf, PathsError> {
    if p.starts_with("~") {
        return Err(PathsError::Tilde(var));
    }
    if !p.is_absolute() {
        return Err(PathsError::Relative(var));
    }
    Ok(p)
}

/// Every root of §5 under one data root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    data: PathBuf,
    kind: DataKind,
    home: PathBuf,
}

impl Paths {
    /// Paths under `data`. `home` is only used for the production log and export locations.
    pub fn new(data: impl Into<PathBuf>, kind: DataKind, home: impl Into<PathBuf>) -> Paths {
        Paths {
            data: data.into(),
            kind,
            home: home.into(),
        }
    }

    /// A non-production root (tests, `WINTOMAC_HOME`).
    pub fn custom(data: impl Into<PathBuf>) -> Paths {
        Paths::new(data, DataKind::Custom, "/")
    }

    /// From the process environment (`cfg!(debug_assertions)` picks the dev default).
    pub fn from_env() -> Result<Paths, PathsError> {
        let (data, kind, home) = resolve(|k| std::env::var_os(k), cfg!(debug_assertions))?;
        Ok(Paths::new(data, kind, home))
    }

    pub fn data(&self) -> &Path {
        &self.data
    }

    pub fn kind(&self) -> DataKind {
        self.kind
    }

    /// `config.toml`: user settings.
    pub fn config_toml(&self) -> PathBuf {
        self.data.join("config.toml")
    }

    /// `state.sqlite`: the index (library, journals, learned results).
    pub fn state_db(&self) -> PathBuf {
        self.data.join("state.sqlite")
    }

    /// `artifacts/`.
    pub fn artifacts(&self) -> PathBuf {
        self.data.join("artifacts")
    }

    /// `artifacts/<runtimes|renderers|components|imported|derived>/`.
    pub fn artifact_kind_dir(&self, kind: ArtifactKind) -> PathBuf {
        self.artifacts().join(kind.dir())
    }

    /// `artifacts/<kind dir>/<name>-<sha8>`, e.g. `artifacts/runtimes/sikarugir-11.0_1-67e29fb3`
    /// (§5 rule 2: content-addressed, never moved). The artifact name already carries its
    /// version.
    pub fn artifact_dir(&self, r: &ArtifactRef) -> PathBuf {
        self.artifact_kind_dir(r.id.kind())
            .join(artifact_dir_name(r))
    }

    /// The directory's path relative to the data root (`artifacts/runtimes/…`).
    pub fn artifact_rel(&self, r: &ArtifactRef) -> String {
        format!("artifacts/{}/{}", r.id.kind().dir(), artifact_dir_name(r))
    }

    /// `downloads/`: resumable downloads and kept archives.
    pub fn downloads(&self) -> PathBuf {
        self.data.join("downloads")
    }

    /// `downloads/<sha256>.part`.
    pub fn download_part(&self, sha256_hex: &str) -> PathBuf {
        self.downloads().join(format!("{sha256_hex}.part"))
    }

    /// `downloads/<sha256>.part.json`: the resume validator (URL, ETag, Last-Modified).
    pub fn download_part_meta(&self, sha256_hex: &str) -> PathBuf {
        self.downloads().join(format!("{sha256_hex}.part.json"))
    }

    /// `downloads/<sha256>.archive`: a verified archive (the reinstall cache).
    pub fn download_archive(&self, sha256_hex: &str) -> PathBuf {
        self.downloads().join(format!("{sha256_hex}.archive"))
    }

    /// `staging/`: extraction scratch, wiped at startup.
    pub fn staging(&self) -> PathBuf {
        self.data.join("staging")
    }

    /// `templates/`.
    pub fn templates(&self) -> PathBuf {
        self.data.join("templates")
    }

    /// `templates/<tmpl-id>/`.
    pub fn template_dir(&self, t: &TemplateId) -> PathBuf {
        self.templates().join(t.to_string())
    }

    /// `prefixes/`.
    pub fn prefixes(&self) -> PathBuf {
        self.data.join("prefixes")
    }

    /// `prefixes/<prefix-id>/`.
    pub fn prefix_dir(&self, p: &PrefixId) -> PathBuf {
        self.prefixes().join(p.as_str())
    }

    /// `shims/`: hidden per-game launch bundles.
    pub fn shims(&self) -> PathBuf {
        self.data.join("shims")
    }

    /// `library/`: non-Steam DRM-free installs.
    pub fn library(&self) -> PathBuf {
        self.data.join("library")
    }

    /// `steam/`.
    pub fn steam(&self) -> PathBuf {
        self.data.join("steam")
    }

    /// `steam/library/SteamLibrary/steamapps/`: the default library's `steamapps`, where the
    /// client looks (`wtm_model::steamapps_on`, §9.6).
    pub fn steam_library(&self) -> PathBuf {
        wtm_model::default_steamapps(&self.data)
    }

    /// `steam/libraries.toml`.
    pub fn steam_libraries_toml(&self) -> PathBuf {
        self.steam().join("libraries.toml")
    }

    /// `steam/accounts/`.
    pub fn steam_accounts(&self) -> PathBuf {
        self.steam().join("accounts")
    }

    /// `steam/pkgcache/`: pinned Windows client packages.
    pub fn steam_pkgcache(&self) -> PathBuf {
        self.steam().join("pkgcache")
    }

    /// `compat/`: ProtonDB and anti-cheat snapshots.
    pub fn compat(&self) -> PathBuf {
        self.data.join("compat")
    }

    /// `cache/`.
    pub fn cache(&self) -> PathBuf {
        self.data.join("cache")
    }

    /// `cache/art/`.
    pub fn cache_art(&self) -> PathBuf {
        self.cache().join("art")
    }

    /// `cache/gstreamer/`.
    pub fn cache_gstreamer(&self) -> PathBuf {
        self.cache().join("gstreamer")
    }

    /// `cache/gstreamer/<runtime name>-<provider sha8>/registry.x86_64.bin` (`GST_REGISTRY`,
    /// §11.3), never `$HOME/.cache`.
    pub fn gstreamer_registry(&self, runtime_name: &str, provider_sha8: &str) -> PathBuf {
        self.cache_gstreamer()
            .join(format!("{runtime_name}-{provider_sha8}"))
            .join("registry.x86_64.bin")
    }

    /// `locks/`: `flock` files shared by the app, the CLI and the stubs.
    pub fn locks(&self) -> PathBuf {
        self.data.join("locks")
    }

    /// `locks/<resource>.lock`.
    pub fn lock_file(&self, resource: &str) -> PathBuf {
        self.locks().join(format!("{resource}.lock"))
    }

    /// `bin/`: copies of the app's sidecars.
    pub fn bin(&self) -> PathBuf {
        self.data.join("bin")
    }

    /// `diag/`: diagnostics output (M4 contracts B4).
    pub fn diag(&self) -> PathBuf {
        self.data.join("diag")
    }

    /// `diag/bundles/`: `diag bundle` archives and their issue text (WP-4.4).
    pub fn diag_bundles(&self) -> PathBuf {
        self.diag().join("bundles")
    }

    /// `diag/bench/`: bench results and baselines (WP-4.4).
    pub fn diag_bench(&self) -> PathBuf {
        self.diag().join("bench")
    }

    /// `games/`: per-game user files (M4 contracts B4).
    pub fn games(&self) -> PathBuf {
        self.data.join("games")
    }

    /// `games/<id>/`, the id with `:` as `-` (`games/steam-588430/`), as the library index names
    /// its files.
    pub fn game_dir(&self, id: &GameId) -> PathBuf {
        self.games().join(id.as_str().replace(':', "-"))
    }

    /// `games/<id>/overrides.toml`: the game's stored user layer (`game_overrides_set`, WP-4.3).
    pub fn game_overrides(&self, id: &GameId) -> PathBuf {
        self.game_dir(id).join("overrides.toml")
    }

    /// Logs: `$DATA/logs` outside production, `~/Library/Logs/jmac` in production.
    pub fn logs(&self) -> PathBuf {
        match self.kind {
            DataKind::Production => self.home.join("Library/Logs/jmac"),
            DataKind::Dev | DataKind::Custom => self.data.join("logs"),
        }
    }

    /// `crash/` under the logs.
    pub fn crash_logs(&self) -> PathBuf {
        self.logs().join("crash")
    }

    /// `sessions/` under the logs.
    pub fn session_logs(&self) -> PathBuf {
        self.logs().join("sessions")
    }

    /// Export state: `~/Library/Application Support/jmac-exports` in production (it survives
    /// "remove jmac data"), `$DATA/../exports-state` otherwise.
    pub fn exports_state(&self) -> PathBuf {
        match self.kind {
            DataKind::Production => self.home.join("Library/Application Support/jmac-exports"),
            DataKind::Dev | DataKind::Custom => self
                .data
                .parent()
                .map(|p| p.join("exports-state"))
                .unwrap_or_else(|| self.data.join("exports-state")),
        }
    }
}

/// `<name>-<sha8>`: the directory name of an installed artifact.
pub fn artifact_dir_name(r: &ArtifactRef) -> String {
    format!("{}-{}", r.id.name(), r.sha8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{ArtifactId, Digest};

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn layout_follows_section_5() {
        let p = Paths::custom("/d");
        let r = ArtifactRef {
            id: ArtifactId::new("runtime/sikarugir-11.0_1").unwrap(),
            version: "11.0_1".into(),
            sha256: Digest::parse_hex(
                "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e",
            )
            .unwrap(),
        };
        assert_eq!(
            p.artifact_dir(&r),
            Path::new("/d/artifacts/runtimes/sikarugir-11.0_1-67e29fb3")
        );
        assert_eq!(
            p.artifact_rel(&r),
            "artifacts/runtimes/sikarugir-11.0_1-67e29fb3"
        );
        assert_eq!(p.download_part("ab"), Path::new("/d/downloads/ab.part"));
        assert_eq!(
            p.download_archive("ab"),
            Path::new("/d/downloads/ab.archive")
        );
        assert_eq!(
            p.lock_file("artifact-x"),
            Path::new("/d/locks/artifact-x.lock")
        );
        assert_eq!(p.state_db(), Path::new("/d/state.sqlite"));
        assert_eq!(
            p.steam_library(),
            Path::new("/d/steam/library/SteamLibrary/steamapps")
        );
        assert_eq!(
            p.gstreamer_registry("sikarugir-11.0_1", "9909b486"),
            Path::new("/d/cache/gstreamer/sikarugir-11.0_1-9909b486/registry.x86_64.bin")
        );
        assert_eq!(p.logs(), Path::new("/d/logs"));
        assert_eq!(p.exports_state(), Path::new("/exports-state"));
        // M4 contracts B4.
        assert_eq!(p.diag_bundles(), Path::new("/d/diag/bundles"));
        assert_eq!(p.diag_bench(), Path::new("/d/diag/bench"));
        assert_eq!(
            p.game_overrides(&GameId::steam(588430)),
            Path::new("/d/games/steam-588430/overrides.toml")
        );
        let local = GameId::local("0b5e6f3a-2c1d-4e8f-9a7b-1c2d3e4f5a6b").unwrap();
        assert_eq!(
            p.game_overrides(&local),
            Path::new("/d/games/local-0b5e6f3a-2c1d-4e8f-9a7b-1c2d3e4f5a6b/overrides.toml")
        );
        let prod = Paths::new(
            "/Users/u/Library/Application Support/jmac",
            DataKind::Production,
            "/Users/u",
        );
        assert_eq!(prod.logs(), Path::new("/Users/u/Library/Logs/jmac"));
        assert_eq!(
            prod.exports_state(),
            Path::new("/Users/u/Library/Application Support/jmac-exports")
        );
    }

    #[test]
    fn resolve_matches_the_core_rules() {
        let (d, k, _) = resolve(env(&[("HOME", "/Users/u")]), true).unwrap();
        assert_eq!(k, DataKind::Dev);
        assert_eq!(
            d,
            Path::new("/Users/u/Library/Application Support/wintomac-dev/home")
        );
        let (d, k, _) = resolve(env(&[("HOME", "/Users/u")]), false).unwrap();
        assert_eq!(k, DataKind::Production);
        assert_eq!(d, Path::new("/Users/u/Library/Application Support/jmac"));
        let (d, k, _) = resolve(
            env(&[("HOME", "/Users/u"), ("WINTOMAC_HOME", "/tmp/it/1")]),
            false,
        )
        .unwrap();
        assert_eq!((d.as_path(), k), (Path::new("/tmp/it/1"), DataKind::Custom));
        for bad in ["~/x", "rel/x"] {
            assert!(resolve(env(&[("HOME", "/Users/u"), ("WINTOMAC_HOME", bad)]), true).is_err());
        }
        assert_eq!(
            resolve(env(&[]), true).unwrap_err(),
            PathsError::Unset("HOME")
        );
    }
}
