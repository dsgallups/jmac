//! Prefixes: the persisted metadata, the environment every process in a prefix shares, the
//! declarative ops reconcile applies, and the handle a `PrefixHost` issues (ARCHITECTURE §4
//! `prefix.rs`, §7.2, §9).
//!
//! **msync invariant.** msync is per wineserver, and a client whose `WINEMSYNC` differs from its
//! server's exits rc=1 [M S01 Q5]. So every process in a prefix gets the same [`PrefixEnv`], which
//! can only be built from the prefix's metadata, its installed runtime and that runtime's resolved
//! requirements, and whose prefix-defining keys cannot be overridden later
//! ([`PrefixEnv::compose`]).

use crate::{
    ArtifactRef, Bitness, CanaryId, DllLink, DllName, DosPath, DriveLetter, EnvError, EnvSet,
    EnvSource, GameId, Millis, RelPath, RendererId, ResolvedRequirements, SignatureId,
    SteamAccountRef, TemplateId, UnixPath,
};
use crate::{DllOverrides, InstalledRuntime, PrefixId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// `<prefix>/wintomac-prefix.toml`, the prefix's commit marker (written last, §5 rule 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrefixMeta {
    pub schema: u32,
    pub id: PrefixId,
    pub role: PrefixRole,
    /// The runtime build this prefix is bound to (pinned by default, §8.5).
    pub runtime: ArtifactRef,
    /// Fixed per prefix; changing it means a new prefix (§11.4 "Compatibility sync").
    pub sync: SyncMode,
    pub template: TemplateId,
    pub drives: DrivePolicy,
    pub user_dirs: UserDirPolicy,
    pub overlay: OverlayManifest,
    pub applied: AppliedState,
    /// The runtime path the registry's `Z:\<runtime>\` values point at; a different current
    /// runtime path triggers the runtime-path fixup (§9.2).
    pub runtime_path_at_fixup: UnixPath,
    /// The revision of the template profile (§9.1 step 3) applied to this prefix, not the one of
    /// the template it was cloned from: whoever re-applies a newer profile records its revision
    /// here (M4 contracts A14).
    pub profile_rev: u32,
}

impl PrefixMeta {
    /// The schema this build writes.
    pub const SCHEMA: u32 = 1;

    /// Readers accept N and N−1 (§5 rule 6).
    pub fn readable_schema(schema: u32) -> bool {
        schema == Self::SCHEMA || schema.saturating_add(1) == Self::SCHEMA
    }
}

/// What a prefix is for.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PrefixRole {
    Game {
        game: GameId,
    },
    /// The Steam client's prefix. v1 has one Steam account (§12.1), and the client is provisioned
    /// and signed in to in Valve's window before wintomac's own QR sign-in may exist (§12.2 step
    /// 9), so the account is recorded when the user signs in and is absent until then (no key in
    /// `wintomac-prefix.toml`). The prefix's id carries no account either:
    /// [`PrefixId::steam_local`] (contract-changes "WP-1.8b" item 1).
    SteamClient {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<SteamAccountRef>,
    },
    Template,
    Export {
        bundle_id: String,
    },
    Scratch,
}

/// Synchronisation mode, fixed per prefix and baked into `PrefixEnv`. (esync exists on no lane.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum SyncMode {
    Msync,
    /// Plain wineserver synchronisation ("Compatibility sync").
    Server,
}

impl SyncMode {
    /// The CLI value of `sync=`.
    pub fn key(self) -> &'static str {
        match self {
            SyncMode::Msync => "msync",
            SyncMode::Server => "server",
        }
    }
}

/// Drive mapping of a prefix (§9.4).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum DrivePolicy {
    /// No `z:`; only the listed letters (`d:` → the install root).
    Scoped { map: Vec<DriveMap> },
    /// `z:` → `/` (the Steam prefix until the M3 check, and `runtime.drives = "open"` recipes).
    Open,
}

/// The configured drive policy before the planner fills in the letters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrivePolicyPref {
    #[default]
    Scoped,
    Open,
}

/// One drive letter and its target.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriveMap {
    pub letter: DriveLetter,
    pub target: UnixPath,
}

/// What `drive_c/users/<user>/{Desktop,Documents,…}` are (§9.4).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum UserDirPolicy {
    /// Real directories inside the prefix (default: no TCC prompts, no writes into `~`).
    RealDirs,
    /// Symlinks into the Mac's home for the listed folders ("Keep saves in my Mac's Documents").
    LinkedToHome { which: Vec<UserDir> },
}

/// A Windows user shell folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UserDir {
    Desktop,
    Documents,
    Downloads,
    Music,
    Pictures,
    Videos,
}

/// Every PrefixLink swap, recorded for exact revert (§9.2).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverlayManifest {
    #[serde(default)]
    pub links: Vec<OverlayLink>,
}

/// One applied link.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverlayLink {
    pub name: DllName,
    pub arch: Bitness,
    pub target: UnixPath,
    /// Compared on reconcile: a write-through keeps the link but changes the target (CCR-0R.3-2).
    pub target_sha256: crate::Digest,
    /// Where Wine's original moved (`.wintomac/displaced/<arch>/<name>.dll`), if one existed.
    pub displaced: Option<RelPath>,
}

/// The desired state reconcile last applied; it diffs new `prefix_ops` against this (§9.2).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppliedState {
    #[serde(default)]
    pub ops: Vec<PrefixOp>,
    /// Redistributable steps that ran or whose registry check already passed (`vcrun2022-x64`).
    #[serde(default)]
    pub redists: BTreeSet<String>,
    /// Allowlisted winetricks verbs that ran in this prefix (M4 contracts A11; WP-4.3). It
    /// reaches `PlanInputs` through the prefix, so it is left out while empty and a prefix
    /// without winetricks serialises, and hashes, as before.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub winetricks: BTreeSet<String>,
}

/// A prefix on disk: its metadata and where it lives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledPrefix {
    pub meta: PrefixMeta,
    /// `prefixes/<id>`, `templates/<id>` or an export's prefix dir.
    pub dir: UnixPath,
    /// `<dir>/pfx`: the `WINEPREFIX`.
    pub pfx: UnixPath,
}

impl InstalledPrefix {
    /// A prefix whose Wine tree is `<dir>/pfx` (the layout of §5).
    pub fn at(meta: PrefixMeta, dir: UnixPath) -> InstalledPrefix {
        let pfx = dir.join_component("pfx");
        InstalledPrefix { meta, dir, pfx }
    }
}

/// The user session the core runs in; the source of `HOME`, `USER`, `LOGNAME`, `TMPDIR`, `LANG`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserSession {
    pub home: UnixPath,
    pub user: String,
    pub logname: String,
    pub tmpdir: UnixPath,
    /// The user's locale mapped to UTF-8 (`en_US.UTF-8` as the fallback, §11.3).
    pub lang: String,
}

/// A `PrefixEnv` that cannot be built or used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PrefixEnvError {
    #[error("prefix {prefix} is bound to {bound}, not {offered}")]
    RuntimeMismatch {
        prefix: PrefixId,
        bound: String,
        offered: String,
    },
    #[error("prefix {prefix} uses msync but runtime {runtime} has no msync")]
    MsyncUnsupported { prefix: PrefixId, runtime: String },
    #[error("runtime {runtime} requires {artifact} ({env}), which is not resolved")]
    MissingRequirement {
        runtime: String,
        artifact: String,
        env: String,
    },
    #[error("runtime {runtime} sets {key}, which only the prefix may set")]
    LockedByRuntime { runtime: String, key: String },
    #[error("handle for {prefix} does not match its environment")]
    HandleMismatch { prefix: PrefixId },
    #[error(transparent)]
    Env(#[from] EnvError),
}

/// The environment every process in one prefix shares (wineserver and every client). It holds the
/// Wine-defining keys only; [`PrefixEnv::compose`] adds the session and per-process keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrefixEnv {
    prefix: PrefixId,
    sync: SyncMode,
    env: EnvSet,
}

/// Keys fixed by the prefix: they must reach every process with exactly the prefix's value (or
/// stay absent if the prefix does not set them, as `WINEMSYNC` in a `Server` prefix).
pub const PREFIX_LOCKED_KEYS: [&str; 3] = ["WINEPREFIX", "WINESERVER", "WINEMSYNC"];

impl PrefixEnv {
    /// Builds the prefix environment, in this order (ARCHITECTURE §11.3):
    /// `PATH`, `WINEPREFIX`, `WINESERVER`, `WINEDEBUG=-all`,
    /// `WINEDLLOVERRIDES=winedbg.exe,winemenubuilder.exe=d`, `WINEMSYNC=1` (msync prefixes), the
    /// runtime's lane quirks, then each resolved requirement (`DYLD_FALLBACK_LIBRARY_PATH=…`).
    pub fn new(
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
        requires: &ResolvedRequirements,
    ) -> Result<PrefixEnv, PrefixEnvError> {
        let meta = &prefix.meta;
        let spec = &runtime.spec;
        if meta.runtime != spec.artifact {
            return Err(PrefixEnvError::RuntimeMismatch {
                prefix: meta.id.clone(),
                bound: format!("{}@{}", meta.runtime.id, meta.runtime.sha8()),
                offered: format!("{}@{}", spec.artifact.id, spec.artifact.sha8()),
            });
        }
        if meta.sync == SyncMode::Msync && !spec.caps.msync {
            return Err(PrefixEnvError::MsyncUnsupported {
                prefix: meta.id.clone(),
                runtime: spec.artifact.id.to_string(),
            });
        }
        // The prefix alone defines these keys: a lane quirk (`env = { WINEMSYNC = "0" }`) or a
        // requirement carried in one of them would break the msync invariant behind `sync()`.
        // `Catalog::validate` rejects such data too; this keeps the rule a type rule.
        let locked = runtime
            .base_env
            .iter()
            .map(|e| e.key.as_str())
            .chain(requires.0.iter().map(|r| r.env.as_str()))
            .find(|k| PREFIX_LOCKED_KEYS.contains(k));
        if let Some(key) = locked {
            return Err(PrefixEnvError::LockedByRuntime {
                runtime: spec.artifact.id.to_string(),
                key: key.to_owned(),
            });
        }
        for req in &spec.requires {
            if !requires
                .0
                .iter()
                .any(|r| r.artifact == req.artifact && r.env == req.env)
            {
                return Err(PrefixEnvError::MissingRequirement {
                    runtime: spec.artifact.id.to_string(),
                    artifact: req.artifact.to_string(),
                    env: req.env.clone(),
                });
            }
        }

        let rt = EnvSource::Runtime {
            artifact: spec.artifact.id.clone(),
        };
        let pfx = EnvSource::Prefix {
            prefix: meta.id.clone(),
        };
        let mut env = EnvSet::new();
        env.set(
            "PATH",
            format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", runtime.bin_dir()),
            rt.clone(),
        )?;
        env.set("WINEPREFIX", prefix.pfx.as_str(), pfx.clone())?;
        env.set("WINESERVER", runtime.wineserver.as_str(), rt)?;
        env.set("WINEDEBUG", "-all", EnvSource::Plan)?;
        env.set(
            "WINEDLLOVERRIDES",
            DllOverrides::base().to_wine_string(),
            EnvSource::Plan,
        )?;
        if meta.sync == SyncMode::Msync {
            env.set("WINEMSYNC", "1", pfx)?;
        }
        env.overlay(&runtime.base_env);
        for r in &requires.0 {
            env.append_path(
                &r.env,
                &r.value,
                EnvSource::Requirement {
                    artifact: r.artifact.clone(),
                },
            )?;
        }
        Ok(PrefixEnv {
            prefix: meta.id.clone(),
            sync: meta.sync,
            env,
        })
    }

    pub fn prefix(&self) -> &PrefixId {
        &self.prefix
    }

    pub fn sync(&self) -> SyncMode {
        self.sync
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.env.get(key)
    }

    pub fn as_env_set(&self) -> &EnvSet {
        &self.env
    }

    /// The complete environment for one process: the session keys, then the prefix keys, then
    /// `extra` (renderer, recipe, Steam, diagnostics keys). `extra` may not change a locked key
    /// ([`PREFIX_LOCKED_KEYS`]) and may only prepend to a requirement's variable (D3DMetal
    /// prepends its `external` dir to `DYLD_FALLBACK_LIBRARY_PATH`, §8.4). An extra
    /// `WINEDLLOVERRIDES` is **merged** onto the prefix's (§11.3: `winemenubuilder.exe=d;
    /// winedbg.exe=d;<renderer>;<recipe>`, a later entry winning per DLL), so a renderer or recipe
    /// override never drops `winedbg.exe=d`; changing one of the prefix's own overrides is refused.
    pub fn compose(&self, session: &UserSession, extra: &EnvSet) -> Result<EnvSet, EnvError> {
        let overrides = self.merged_overrides(extra)?;
        for e in extra.iter() {
            let base = self.env.get(&e.key);
            if PREFIX_LOCKED_KEYS.contains(&e.key.as_str()) && base != Some(e.value.as_str()) {
                return Err(EnvError::Locked { key: e.key.clone() });
            }
            if let Some(base) = base
                && e.key.starts_with("DYLD_")
                && e.value != base
                && !e.value.ends_with(&format!(":{base}"))
            {
                return Err(EnvError::DroppedPrefixValue {
                    key: e.key.clone(),
                    required: base.to_owned(),
                });
            }
        }
        let mut out = EnvSet::new();
        out.set("HOME", session.home.as_str(), EnvSource::Session)?;
        out.set("USER", session.user.clone(), EnvSource::Session)?;
        out.set("LOGNAME", session.logname.clone(), EnvSource::Session)?;
        out.set("TMPDIR", session.tmpdir.as_str(), EnvSource::Session)?;
        out.set("LANG", session.lang.clone(), EnvSource::Session)?;
        out.overlay(&self.env);
        out.overlay(extra);
        if let Some((value, source)) = overrides {
            out.set("WINEDLLOVERRIDES", value, source)?;
        }
        Ok(out)
    }

    /// The prefix's `WINEDLLOVERRIDES` with `extra`'s merged on top, when `extra` sets it.
    fn merged_overrides(&self, extra: &EnvSet) -> Result<Option<(String, EnvSource)>, EnvError> {
        let Some(e) = extra.entry("WINEDLLOVERRIDES") else {
            return Ok(None);
        };
        let parse = |v: &str| {
            DllOverrides::parse_wine_string(v).map_err(|entry| EnvError::BadDllOverrides { entry })
        };
        let mut merged = parse(self.env.get("WINEDLLOVERRIDES").unwrap_or_default())?;
        let add = parse(&e.value)?;
        for (name, mode) in &add.0 {
            if let Some(base) = merged.0.get(name)
                && base != mode
            {
                return Err(EnvError::DllOverrideLocked {
                    name: name.to_string(),
                    required: base.to_string(),
                });
            }
        }
        merged.merge(&add);
        Ok(Some((merged.to_wine_string(), e.source.clone())))
    }
}

/// A prefix's desired state, one op at a time; `reconcile()` applies only the difference from
/// `AppliedState` (§9.2). On the default path the list is empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PrefixOp {
    Link(DllLink),
    Unlink {
        name: DllName,
        arch: Bitness,
    },
    Registry(RegOp),
    File(FileEdit),
    /// `None` removes the letter.
    Drive {
        letter: DriveLetter,
        target: Option<UnixPath>,
    },
    UserDirs {
        policy: UserDirPolicy,
    },
    Redist(RedistStep),
    /// A config file a linked DLL reads beside itself (cnc-ddraw's `ddraw.ini`), written from
    /// its artifact's own copy; a file the user changed is never overwritten.
    Seed(SeedFile),
}

/// A registry write or delete (`data: None` deletes the value).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegOp {
    pub hive: Hive,
    /// `Software\Wine\Mac Driver` (no root; the hive gives it).
    pub key: String,
    /// The value name; empty = the key's default value.
    pub value: String,
    pub data: Option<RegData>,
}

/// One of Wine's text hives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Hive {
    /// `HKEY_LOCAL_MACHINE` → `system.reg`.
    System,
    /// `HKEY_CURRENT_USER` → `user.reg`.
    User,
    /// `HKEY_USERS\.Default` → `userdef.reg`.
    UserDefault,
}

impl Hive {
    pub fn file_name(self) -> &'static str {
        match self {
            Hive::System => "system.reg",
            Hive::User => "user.reg",
            Hive::UserDefault => "userdef.reg",
        }
    }

    /// The root as `reg.exe` spells it.
    pub fn root(self) -> &'static str {
        match self {
            Hive::System => "HKEY_LOCAL_MACHINE",
            Hive::User => "HKEY_CURRENT_USER",
            Hive::UserDefault => "HKEY_USERS\\.Default",
        }
    }
}

/// Registry value data.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "kebab-case")]
pub enum RegData {
    Sz(String),
    ExpandSz(String),
    MultiSz(Vec<String>),
    Dword(u32),
    Qword(u64),
    Binary(Vec<u8>),
}

/// A registry condition (redistributable `done_if`, Steam's `ActiveUser != 0` ready probe).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegCheck {
    pub hive: Hive,
    pub key: String,
    pub value: String,
    pub expect: RegExpect,
}

/// What a `RegCheck` expects.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "kebab-case")]
pub enum RegExpect {
    Exists,
    Absent,
    Equals(RegData),
    /// A DWORD/QWORD that is present and not zero.
    NonZero,
}

/// A config-file edit inside the prefix (mirrors protonfixes' `set_ini_options`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEdit {
    /// `%USERPROFILE%/AppData/…` or `C:/…`; resolved inside the prefix, never outside it.
    pub path: String,
    pub format: FileFormat,
    pub section: Option<String>,
    pub key: String,
    /// `None` deletes the key.
    pub value: Option<String>,
}

/// A config file the product writes into the prefix (`PrefixOp::Seed`): `template`, a file of a
/// renderer's artifact, with `set` written into its `[section]` (keys whose lines the template has
/// keep their place and spelling; the others go right after the section header). It is written
/// only where the file is absent or still holds what the product or the artifact put there: what
/// the product last wrote at that path (the prefix's seed record, `pfx/.wintomac/seeds.toml`,
/// which outlives the op) or this op's rendering, or, where the product never wrote and no seed op
/// of that path is applied, the template itself (what cnc-ddraw writes when it finds no ini; once
/// the product wrote the file, the template is the user's stock values, also after the op was
/// dropped and re-added). Anything else is the user's and is never written; when the op is
/// dropped, the file is removed only while it still holds what the product last wrote
/// (`wtm_prefix::seed`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedFile {
    /// Inside `pfx/`, beside the DLL that reads it: `drive_c/windows/syswow64/ddraw.ini`.
    pub path: RelPath,
    /// The artifact's own copy in the store (`<artifact root>/ddraw.ini`).
    pub template: UnixPath,
    /// The INI section the keys go in (`ddraw`).
    pub section: String,
    /// Key → value (`windowed` → `true`).
    pub set: BTreeMap<String, String>,
}

/// The format of an edited file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileFormat {
    Ini,
    Xml,
}

/// One redistributable installer run (the game's own shipped installer, silently, §12.2 step 6).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedistStep {
    /// `vcrun2022-x64` (a `catalog/redists.toml` id).
    pub id: String,
    pub exe: DosPath,
    pub args: Vec<String>,
    /// Skip the step when every check already passes.
    pub done_if: Vec<RegCheck>,
    pub deadline: Millis,
}

/// A running prefix's handle, issued only by a `PrefixProcesses` implementation (a `PrefixHost`,
/// or testkit's `DirectWineExec` before the supervisor lands).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixHandle {
    id: PrefixId,
    pfx: UnixPath,
    env: PrefixEnv,
}

impl PrefixHandle {
    /// Pairs a prefix with its environment; fails unless the environment was built for exactly
    /// this prefix (same id and `WINEPREFIX`).
    pub fn new(prefix: &InstalledPrefix, env: PrefixEnv) -> Result<PrefixHandle, PrefixEnvError> {
        if env.prefix() != &prefix.meta.id || env.get("WINEPREFIX") != Some(prefix.pfx.as_str()) {
            return Err(PrefixEnvError::HandleMismatch {
                prefix: prefix.meta.id.clone(),
            });
        }
        Ok(PrefixHandle {
            id: prefix.meta.id.clone(),
            pfx: prefix.pfx.clone(),
            env,
        })
    }

    pub fn id(&self) -> &PrefixId {
        &self.id
    }

    pub fn pfx(&self) -> &UnixPath {
        &self.pfx
    }

    pub fn env(&self) -> &PrefixEnv {
        &self.env
    }
}

/// How long a wineserver lingers after its last client (`wineserver -f -p<linger>`, §7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Linger(pub u16);

impl Linger {
    /// Game prefixes.
    pub const GAME: Linger = Linger(3);
    /// A speculative warm (§11.5) and the Steam prefix while its client runs.
    pub const WARM: Linger = Linger(30);

    /// The wineserver argument (`-p3`).
    pub fn arg(self) -> String {
        format!("-p{}", self.0)
    }
}

/// `wineboot` modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WinebootMode {
    /// `-i`: initialise a new prefix (templates only).
    Init,
    /// `-u`: update after a runtime change (`InPlaceUpgrade`).
    Update,
    /// `-s`: shut down.
    Shutdown,
    /// `-e`: end the session.
    EndSession,
    /// `-r`: restart.
    Restart,
    /// `-k`: kill running processes.
    Kill,
}

impl WinebootMode {
    pub fn arg(self) -> &'static str {
        match self {
            WinebootMode::Init => "-i",
            WinebootMode::Update => "-u",
            WinebootMode::Shutdown => "-s",
            WinebootMode::EndSession => "-e",
            WinebootMode::Restart => "-r",
            WinebootMode::Kill => "-k",
        }
    }
}

/// How `MigratePrefix` moves a prefix to another runtime (§8.5).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum MigrationKind {
    /// `wineboot -u` under the new runtime.
    InPlaceUpgrade { to: ArtifactRef },
    /// A fresh template clone plus `drive_c/users/*` and the declared save paths (always across
    /// translators).
    FreshWithUserData { to: ArtifactRef },
}

/// How `ResetPrefix` resets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResetKind {
    /// Fresh template clone, then copy back `drive_c/users/<user>` and declared save paths.
    KeepSaves,
    Full,
}

/// A template's validation: the canaries that ran in a throwaway clone (§9.1 steps 4–5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ValidationReport {
    pub runtime: ArtifactRef,
    pub template: TemplateId,
    pub profile_rev: u32,
    /// The template is marked ready only if every required canary passed.
    pub ready: bool,
    pub results: Vec<CanaryResult>,
}

impl ValidationReport {
    /// Renderers with at least one failed canary: disabled for this runtime (§9.1 step 5).
    pub fn disabled_renderers(&self) -> BTreeSet<RendererId> {
        self.results
            .iter()
            .filter(|r| !r.passed)
            .filter_map(|r| r.renderer.clone())
            .collect()
    }
}

/// One canary run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CanaryResult {
    pub canary: CanaryId,
    /// The test app (`d3d11tri.exe`).
    pub app: String,
    pub renderer: Option<RendererId>,
    pub bitness: Bitness,
    pub passed: bool,
    pub elapsed: Millis,
    pub signature: Option<SignatureId>,
}
