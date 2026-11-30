//! wtm-shim: per-game shim bundle writer: Info.plist, icon, loader clone, ad-hoc codesign, lsregister
//!
//! Owner: Team Platform (WP-1.4) (docs/MILESTONES.md). Created empty by WP-0.1.
//!
//! A shim is the hidden app bundle a game runs as (ARCHITECTURE §11.2, `LaunchModel::DirectShim`):
//!
//! ```text
//! $DATA/shims/<slug>-<rt8>.app/Contents/
//!   Info.plist       bundle id io.github.dsgallups.jmac.lib.<slug>, the game keys, a WintomacShim marker;
//!                    CFBundleName <title>, CFBundleDisplayName <slug>-<rt8>, LSHasLocalizedDisplayName
//!   PkgInfo
//!   MacOS/<slug>     clone of <runtime>/lib/wine/x86_64-unix/wine (the loader IS the executable)
//!   MacOS/ntdll.so   symlink → <runtime>/…/ntdll.so (how the loader finds its runtime)
//!   Resources/AppIcon.icns
//!   Resources/en.lproj/InfoPlist.strings   CFBundleDisplayName/CFBundleName <title>
//! ```
//!
//! The file name stays the unique, stable `<slug>-<rt8>.app`; Finder, the Dock and Cmd+Tab show
//! the title through the localized display name ([`info`]'s module docs; schema 2, the M3
//! sitting's row 37: schema 1 bundles showed their file name in the switcher).
//!
//! [`ensure`] (and [`ShimWriter::ensure`]) is what the core `sessions` service calls before
//! `wtm-plan::plan` (§3.2); the supervisor never does. It:
//!
//! 1. checks the existing bundle (marker, executable, display name, link, signature) and keeps
//!    it when it is intact: a shim is regenerated **only** when the runtime digest changes, the
//!    layout ([`SHIM_SCHEMA`]) changes or the bundle is damaged, so its bundle id and cdhash, and
//!    with them TCC grants and the Metal shader cache, stay stable (§11.2 "Stability"). A changed
//!    title or icon is reported as [`Drift`] and applied only on request
//!    ([`EnsureOptions::refresh_identity`]);
//! 2. otherwise builds a new bundle in a private sibling directory: `Info.plist` and the
//!    localized `InfoPlist.strings`, an APFS clone of the loader given `u+w` (the store is
//!    read-only, §5 rule 10), the absolute `ntdll.so` link, `AppIcon.icns`, then an inside-out
//!    ad-hoc signature (executable, then bundle) that it verifies non-strictly (the link leaves
//!    the bundle, so `--strict` fails [M WP-0R.1 §5]);
//! 3. swaps it into place atomically (`renamex_np`), so nothing ever writes into a live bundle;
//! 4. registers it with `lsregister -f` (a never-registered bundle can miss identification on
//!    its first direct spawn [M S04 §1.4]) and keeps `.metadata_never_index` on the shims root;
//! 5. returns a [`Prewarm`] request until the shim has been pre-warmed: one `cmd /c exit` through
//!    the shim absorbs the Rosetta AOT cost of the new loader path at install time instead of at
//!    Play. The core runs it through `PrefixProcesses` (the hook) and then calls
//!    [`ShimWriter::mark_prewarmed`].
//!
//! The "Steam (Windows)" shim ([`ShimTarget::steam_client`]) is the same bundle without the game
//! keys, so the Dock never says "wine" for the Steam client (§11.2).
//!
//! Concurrency: one `flock` per shim name under `<root>/.locks/` serialises the app, the CLI
//! and tests.
//!
//! Removal ([`ShimWriter::remove`]) unregisters first and deletes second, and unregisters a
//! bundle whose directory is already gone: LaunchServices keeps a deleted bundle registered
//! (attended run 2, row 5: a passing case deleted its directory, shim included, before the
//! shim's removal, which then skipped `lsregister -u`). [`stale_registrations`] finds such
//! leftovers from `lsregister -dump` for `doctor`.
#![forbid(unsafe_code)]

pub mod icns;
pub mod info;

pub use info::ShimMarker;

use sha2::{Digest as _, Sha256};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_model::{
    CoreError, DosPath, ErrorKind, GameView, IconImage, InstalledRuntime, LaunchModel, Millis,
    PrefixId, ProcClass, ProcessSpec, Program, Qos, ReadyProbe, ShimRef, SigningIdentity, UnixPath,
};
use wtm_sys::clonefile;
use wtm_sys::codesign::{self, CodesignError, SignOptions};
use wtm_sys::lsregister;
use wtm_sys::renamex;
use wtm_sys::spawn::ToolError;

/// The bundle-id namespace of library shims (`…lib.<slug>`, §11.2).
pub const LIB_NAMESPACE: &str = "io.github.dsgallups.jmac.lib";
/// The slug (and executable name) of the "Steam (Windows)" shim.
pub const STEAM_CLIENT_SLUG: &str = "steam-client";
/// Its Dock title.
pub const STEAM_CLIENT_TITLE: &str = "Steam (Windows)";
/// The layout version in each bundle's marker; a different one is rebuilt (in place: same path,
/// same bundle id, a new cdhash). 2: the localized display name (`InfoPlist.strings`).
pub const SHIM_SCHEMA: u32 = 2;
/// How long the pre-warm may take (cold: 1.8 s measured [M WP-0R.1]; generous for a busy Mac).
pub const PREWARM_DEADLINE: Duration = Duration::from_secs(120);
/// How long `ensure` waits for another process building the same shim.
pub const LOCK_WAIT: Duration = Duration::from_secs(120);

/// What a shim launches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShimKind {
    Game,
    /// The non-game "Steam (Windows)" shim.
    SteamClient,
}

impl ShimKind {
    pub fn key(self) -> &'static str {
        match self {
            ShimKind::Game => "game",
            ShimKind::SteamClient => "steam-client",
        }
    }
}

/// What a shim is for: its slug (bundle name, executable, bundle-id suffix) and title.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ShimTarget {
    kind: ShimKind,
    slug: String,
    title: String,
}

impl ShimTarget {
    /// A game's shim. `slug` must already be a slug (`wtm_model::slug`), fixed when the game was
    /// added; `steam-client` is reserved.
    pub fn game(
        slug: impl Into<String>,
        title: impl Into<String>,
    ) -> Result<ShimTarget, ShimError> {
        let slug = slug.into();
        let title = title.into();
        if slug.is_empty() || wtm_model::slug(&slug) != slug {
            return Err(ShimError::InvalidTarget(format!("{slug:?} is not a slug")));
        }
        if slug == STEAM_CLIENT_SLUG {
            return Err(ShimError::InvalidTarget(format!(
                "the slug {slug:?} is reserved for the Steam client's shim"
            )));
        }
        let title = title.trim().to_owned();
        if title.is_empty() || title.chars().any(char::is_control) || title.chars().count() > 255 {
            return Err(ShimError::InvalidTarget(format!(
                "bad title {title:?} (empty, control characters or over 255 characters)"
            )));
        }
        Ok(ShimTarget {
            kind: ShimKind::Game,
            slug,
            title,
        })
    }

    /// The shim of a library game.
    pub fn for_game(game: &GameView) -> Result<ShimTarget, ShimError> {
        ShimTarget::game(game.slug.clone(), game.title.clone())
    }

    /// The "Steam (Windows)" shim (§11.2).
    pub fn steam_client() -> ShimTarget {
        ShimTarget {
            kind: ShimKind::SteamClient,
            slug: STEAM_CLIENT_SLUG.to_owned(),
            title: STEAM_CLIENT_TITLE.to_owned(),
        }
    }

    pub fn kind(&self) -> ShimKind {
        self.kind
    }

    pub fn slug(&self) -> &str {
        &self.slug
    }

    pub fn title(&self) -> &str {
        &self.title
    }
}

/// A shim problem.
#[derive(Debug, thiserror::Error)]
pub enum ShimError {
    #[error("invalid shim target: {0}")]
    InvalidTarget(String),
    #[error("runtime {runtime} cannot back a shim: {why}")]
    Runtime { runtime: String, why: String },
    #[error("{0}")]
    Unsupported(String),
    #[error("{what} {path}: {source}")]
    Io {
        what: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Codesign(#[from] CodesignError),
    #[error("LaunchServices registration: {0}")]
    Register(#[source] ToolError),
    #[error("Info.plist {path}: {why}")]
    Plist { path: PathBuf, why: String },
    #[error("icon: {0}")]
    Icon(String),
    #[error("another process is building {0} (waited {LOCK_WAIT:?})")]
    Busy(PathBuf),
}

impl ShimError {
    /// The core's error kind for this failure (§3.3).
    pub fn kind(&self) -> ErrorKind {
        match self {
            ShimError::InvalidTarget(_) => ErrorKind::InvalidInput,
            ShimError::Runtime { .. } => ErrorKind::NotFound,
            ShimError::Unsupported(_) | ShimError::Codesign(CodesignError::Unsupported(_)) => {
                ErrorKind::Unsupported
            }
            ShimError::Io { source, .. } if source.raw_os_error() == Some(28) => ErrorKind::NoSpace,
            ShimError::Busy(_) => ErrorKind::Busy,
            ShimError::Register(ToolError::TimedOut { .. })
            | ShimError::Codesign(CodesignError::Tool(ToolError::TimedOut { .. })) => {
                ErrorKind::Timeout
            }
            _ => ErrorKind::Internal,
        }
    }
}

impl From<ShimError> for CoreError {
    fn from(e: ShimError) -> CoreError {
        CoreError::new(e.kind(), e.to_string())
    }
}

fn io_err(what: &'static str, path: &Path) -> impl FnOnce(io::Error) -> ShimError + use<> {
    let path = path.to_path_buf();
    move |source| ShimError::Io { what, path, source }
}

/// Options for one `ensure`.
#[derive(Debug, Clone, Copy, Default)]
pub struct EnsureOptions {
    /// Rebuild when only the title or icon changed. Off by default: a rebuild changes the
    /// cdhash, which costs the shim its TCC grants (§11.2 "Stability").
    pub refresh_identity: bool,
}

/// What `ensure` did to the bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The existing bundle was kept.
    Unchanged,
    /// There was no bundle.
    Created,
    /// The bundle was replaced, and why.
    Rebuilt(String),
}

/// A difference `ensure` saw but did not act on (see [`EnsureOptions::refresh_identity`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drift {
    Title { bundle: String, wanted: String },
    Icon,
}

/// The pre-warm the core runs through the shim (§11.2): `cmd /c exit`, `DirectShim`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prewarm {
    pub shim: ShimRef,
    pub launch_model: LaunchModel,
    pub program: Program,
    pub deadline: Duration,
}

impl Prewarm {
    fn for_shim(shim: &ShimRef) -> Result<Prewarm, ShimError> {
        let exe = DosPath::new("C:\\windows\\system32\\cmd.exe")
            .map_err(|e| ShimError::InvalidTarget(e.to_string()))?;
        Ok(Prewarm {
            shim: shim.clone(),
            launch_model: LaunchModel::DirectShim {
                bundle: shim.bundle.clone(),
            },
            program: Program {
                exe,
                args: vec!["/c".into(), "exit".into()],
                cwd: None,
            },
            deadline: PREWARM_DEADLINE,
        })
    }

    /// The `ProcessSpec` for `PrefixProcesses::spawn` in `prefix`, logging to `log`.
    pub fn process_spec(&self, prefix: PrefixId, log: UnixPath) -> ProcessSpec {
        ProcessSpec {
            prefix,
            program: self.program.clone(),
            extra_env: wtm_model::EnvSet::new(),
            launch_model: self.launch_model.clone(),
            class: ProcClass::Tool,
            qos: Qos::UserInitiated,
            log,
            ready: ReadyProbe::None,
            ready_deadline: Millis::from_secs(self.deadline.as_secs()),
        }
    }

    /// The argv a launcher passes after the shim executable (`C:\…\cmd.exe /c exit`).
    pub fn argv(&self) -> Vec<String> {
        let mut v = vec![self.program.exe.as_str().to_owned()];
        v.extend(self.program.args.iter().cloned());
        v
    }
}

/// The result of [`ShimWriter::ensure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ensured {
    pub shim: ShimRef,
    pub change: Change,
    pub drift: Vec<Drift>,
    /// `Some` until [`ShimWriter::mark_prewarmed`] records a pre-warm of this exact bundle.
    pub prewarm: Option<Prewarm>,
    /// The bundle's cdhash (stable while the bundle is kept).
    pub cdhash: Option<String>,
    /// LaunchServices was (re-)told about the bundle in this call.
    pub registered: bool,
}

/// How a writer tells LaunchServices about its bundles. [`LaunchServices`] (the default) runs
/// `lsregister`; unit tests pass a fake to see what is called, and in which order.
pub trait Registrar: std::fmt::Debug + Send + Sync {
    /// `lsregister -f <bundle>`.
    fn register(&self, bundle: &Path) -> Result<(), ToolError>;
    /// `lsregister -u <bundle>`; also for a bundle whose directory is gone. A path that is not
    /// registered is [`ToolError::Failed`] (`wtm_sys::lsregister::is_not_registered`).
    fn unregister(&self, bundle: &Path) -> Result<(), ToolError>;
    /// Whether LaunchServices lists `bundle` under `bundle_id`.
    fn is_registered(&self, bundle_id: &str, bundle: &Path) -> bool;
}

/// The system's LaunchServices, through `wtm_sys::lsregister`.
#[derive(Debug, Clone, Copy, Default)]
pub struct LaunchServices;

impl Registrar for LaunchServices {
    fn register(&self, bundle: &Path) -> Result<(), ToolError> {
        lsregister::register(bundle)
    }

    fn unregister(&self, bundle: &Path) -> Result<(), ToolError> {
        lsregister::unregister(bundle)
    }

    fn is_registered(&self, bundle_id: &str, bundle: &Path) -> bool {
        lsregister::is_registered(bundle_id, bundle)
    }
}

/// Writes, checks and removes shims under one root (`$DATA/shims`).
#[derive(Debug, Clone)]
pub struct ShimWriter {
    root: PathBuf,
    namespace: String,
    signing: SigningIdentity,
    /// `None`: no LaunchServices at all ([`ShimWriter::without_registration`]).
    registrar: Option<Arc<dyn Registrar>>,
}

/// `ShimWriter::new(root).ensure(target, runtime, icon)`: the entry point the core calls.
pub fn ensure(
    root: &Path,
    target: &ShimTarget,
    runtime: &InstalledRuntime,
    icon: Option<&IconImage>,
) -> Result<Ensured, ShimError> {
    ShimWriter::new(root).ensure(target, runtime, icon)
}

fn sha256_hex(bytes: impl AsRef<[u8]>) -> String {
    Sha256::digest(bytes.as_ref())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn sha256_file(p: &Path) -> io::Result<String> {
    let mut f = fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The hash a bundle's marker records for the placeholder icon.
fn placeholder_sha256(target: &ShimTarget) -> String {
    sha256_hex(format!("placeholder:{}", target.slug))
}

/// What the icon of a target is built from, and its hash (raw pixels, not the encoded file, so
/// the comparison is cheap).
fn icon_source(target: &ShimTarget, icon: Option<&IconImage>) -> (IconImage, String) {
    match icon {
        Some(i) => {
            let mut h = Sha256::new();
            h.update(i.width.to_le_bytes());
            h.update(i.height.to_le_bytes());
            h.update(&i.rgba);
            let hex = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
            (i.clone(), hex)
        }
        None => (icns::placeholder(&target.slug), placeholder_sha256(target)),
    }
}

/// Why an existing bundle cannot be kept, or that it can.
enum Inspection {
    Missing,
    Keep { marker: ShimMarker },
    Replace(String),
}

impl ShimWriter {
    /// Shims under `root` (`$DATA/shims`), product bundle ids, ad-hoc signing, registered.
    pub fn new(root: impl Into<PathBuf>) -> ShimWriter {
        ShimWriter {
            root: root.into(),
            namespace: LIB_NAMESPACE.to_owned(),
            signing: SigningIdentity::AdHoc,
            registrar: Some(Arc::new(LaunchServices)),
        }
    }

    /// Another bundle-id namespace (tests use `io.github.dsgallups.wintomac.it`, so no product
    /// `…lib.<slug>` id is ever registered by a test, as R1 did with `…m0r.r1`).
    pub fn with_namespace(mut self, ns: impl Into<String>) -> ShimWriter {
        self.namespace = ns.into();
        self
    }

    /// The signing identity (§20; only ad hoc in v1).
    pub fn with_signing(mut self, s: SigningIdentity) -> ShimWriter {
        self.signing = s;
        self
    }

    /// Skips LaunchServices (unit tests with throwaway bundles).
    pub fn without_registration(mut self) -> ShimWriter {
        self.registrar = None;
        self
    }

    /// Another [`Registrar`] than the system's LaunchServices (unit tests).
    pub fn with_registrar(mut self, r: Arc<dyn Registrar>) -> ShimWriter {
        self.registrar = Some(r);
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<namespace>.<slug>`.
    pub fn bundle_id(&self, target: &ShimTarget) -> String {
        format!("{}.{}", self.namespace, target.slug)
    }

    /// `<slug>-<rt8>`: the bundle's file name without `.app` (and its unlocalized display name).
    fn name(target: &ShimTarget, runtime: &InstalledRuntime) -> String {
        format!("{}-{}", target.slug, runtime.spec.artifact.sha8())
    }

    /// `<root>/<slug>-<rt8>.app`.
    pub fn bundle_path(&self, target: &ShimTarget, runtime: &InstalledRuntime) -> PathBuf {
        self.root
            .join(format!("{}.app", Self::name(target, runtime)))
    }

    fn shim_ref(&self, target: &ShimTarget, bundle: &Path) -> Result<ShimRef, ShimError> {
        let up = |p: &Path| {
            UnixPath::new(p).map_err(|e| ShimError::InvalidTarget(format!("shim path: {e}")))
        };
        Ok(ShimRef {
            bundle: up(bundle)?,
            executable: up(&bundle.join("Contents/MacOS").join(&target.slug))?,
            bundle_id: self.bundle_id(target),
        })
    }

    fn check_runtime(&self, runtime: &InstalledRuntime) -> Result<(), ShimError> {
        let id = runtime.spec.artifact.id.to_string();
        let bad = |why: String| ShimError::Runtime {
            runtime: id.clone(),
            why,
        };
        match fs::metadata(runtime.loader.as_path()) {
            Ok(m) if m.is_file() => {}
            Ok(_) => return Err(bad(format!("{} is not a file", runtime.loader))),
            Err(e) => return Err(bad(format!("loader {}: {e}", runtime.loader))),
        }
        if !runtime.ntdll.as_path().is_file() {
            return Err(bad(format!("ntdll {} is missing", runtime.ntdll)));
        }
        if let Some(ent) = &runtime.spec.requires_entitlement
            && self.signing == SigningIdentity::AdHoc
        {
            return Err(ShimError::Unsupported(format!(
                "runtime {id} needs the {ent} entitlement, which an ad-hoc signature cannot grant (§20)"
            )));
        }
        Ok(())
    }

    fn marker(
        &self,
        target: &ShimTarget,
        runtime: &InstalledRuntime,
        icon_sha256: &str,
    ) -> Result<ShimMarker, ShimError> {
        Ok(ShimMarker {
            schema: SHIM_SCHEMA,
            kind: target.kind.key().to_owned(),
            runtime: runtime.spec.artifact.id.to_string(),
            runtime_sha256: runtime.spec.artifact.sha256.to_string(),
            loader_sha256: sha256_file(runtime.loader.as_path())
                .map_err(io_err("hash", runtime.loader.as_path()))?,
            icon_sha256: icon_sha256.to_owned(),
            title: target.title.clone(),
        })
    }

    fn inspect(
        &self,
        bundle: &Path,
        target: &ShimTarget,
        runtime: &InstalledRuntime,
    ) -> Inspection {
        if fs::symlink_metadata(bundle).is_err() {
            return Inspection::Missing;
        }
        let facts = match info::read(&bundle.join("Contents/Info.plist")) {
            Ok(f) => f,
            Err(e) => return Inspection::Replace(format!("unreadable Info.plist: {e}")),
        };
        let Some(marker) = facts.marker else {
            return Inspection::Replace("no WintomacShim marker".into());
        };
        if marker.schema != SHIM_SCHEMA {
            return Inspection::Replace(format!(
                "shim schema {} (current {SHIM_SCHEMA})",
                marker.schema
            ));
        }
        if marker.runtime_sha256 != runtime.spec.artifact.sha256.to_string() {
            return Inspection::Replace("the runtime digest changed".into());
        }
        if marker.kind != target.kind.key() {
            return Inspection::Replace(format!("kind {} ≠ {}", marker.kind, target.kind.key()));
        }
        if facts.bundle_id.as_deref() != Some(self.bundle_id(target).as_str()) {
            return Inspection::Replace(format!("bundle id {:?}", facts.bundle_id));
        }
        if facts.executable.as_deref() != Some(target.slug.as_str()) {
            return Inspection::Replace(format!("executable {:?}", facts.executable));
        }
        // The switcher's name (schema 2): the unlocalized display name must be the file name, or
        // LaunchServices ignores the localized title.
        let stem = Self::name(target, runtime);
        if !facts.localized || facts.display_name.as_deref() != Some(stem.as_str()) {
            return Inspection::Replace(format!(
                "display name {:?} (localized: {})",
                facts.display_name, facts.localized
            ));
        }
        match info::read_strings(&bundle.join("Contents").join(info::LOCALIZED_STRINGS)) {
            Ok(n) if n.display_name.as_deref() == Some(marker.title.as_str()) => {}
            Ok(n) => {
                return Inspection::Replace(format!("localized name {:?}", n.display_name));
            }
            Err(e) => return Inspection::Replace(format!("InfoPlist.strings: {e}")),
        }
        let macos = bundle.join("Contents/MacOS");
        // The clone's content is the runtime's loader plus our signature: the marker's runtime
        // digest names the loader (the store is immutable) and the signature check below covers
        // the bytes.
        match fs::symlink_metadata(macos.join(&target.slug)) {
            Ok(exe) if exe.is_file() => {}
            _ => return Inspection::Replace("the loader clone is missing".into()),
        }
        match fs::read_link(macos.join("ntdll.so")) {
            Ok(t) if t == runtime.ntdll.as_path() => {}
            Ok(t) => {
                return Inspection::Replace(format!("ntdll.so points to {}", t.display()));
            }
            Err(_) => return Inspection::Replace("the ntdll.so link is missing".into()),
        }
        if !bundle.join("Contents/Resources/AppIcon.icns").is_file() {
            return Inspection::Replace("AppIcon.icns is missing".into());
        }
        if let Err(e) = codesign::verify(bundle, false) {
            return Inspection::Replace(format!("signature: {e}"));
        }
        Inspection::Keep { marker }
    }

    fn lock(&self, name: &str) -> Result<fs::File, ShimError> {
        let dir = self.root.join(".locks");
        fs::create_dir_all(&dir).map_err(io_err("create", &dir))?;
        let p = dir.join(format!("{name}.lock"));
        let f = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&p)
            .map_err(io_err("open", &p))?;
        let t0 = Instant::now();
        loop {
            match f.try_lock() {
                Ok(()) => return Ok(f),
                Err(fs::TryLockError::WouldBlock) => {
                    if t0.elapsed() >= LOCK_WAIT {
                        return Err(ShimError::Busy(p));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(fs::TryLockError::Error(e)) => return Err(io_err("lock", &p)(e)),
            }
        }
    }

    fn never_index(&self) -> Result<(), ShimError> {
        let p = self.root.join(".metadata_never_index");
        if !p.exists() {
            fs::write(&p, b"").map_err(io_err("write", &p))?;
        }
        Ok(())
    }

    fn prewarm_marker(&self, bundle: &Path) -> PathBuf {
        let name = bundle
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.root.join(format!(".{name}.prewarmed"))
    }

    /// Removes a directory tree we own, restoring `u+w` first (a clone of a read-only tree).
    fn remove_tree(p: &Path) -> Result<(), ShimError> {
        if fs::symlink_metadata(p).is_err() {
            return Ok(());
        }
        clonefile::make_writable(p, true).map_err(io_err("chmod", p))?;
        fs::remove_dir_all(p).map_err(io_err("remove", p))
    }

    /// Leftover build directories of `name` (a crashed builder's); called under the name's lock.
    fn sweep_builds(&self, name: &str) {
        let prefix = format!(".{name}.build-");
        if let Ok(rd) = fs::read_dir(&self.root) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with(&prefix) {
                    let _ = Self::remove_tree(&e.path());
                }
            }
        }
    }

    fn build(
        &self,
        dir: &Path,
        target: &ShimTarget,
        runtime: &InstalledRuntime,
        icon: &IconImage,
        marker: &ShimMarker,
    ) -> Result<(), ShimError> {
        let contents = dir.join("Contents");
        let macos = contents.join("MacOS");
        let resources = contents.join("Resources");
        fs::create_dir_all(&macos).map_err(io_err("create", &macos))?;
        fs::create_dir_all(&resources).map_err(io_err("create", &resources))?;
        let id = info::Identity {
            bundle_id: self.bundle_id(target),
            executable: target.slug.clone(),
            title: target.title.clone(),
            kind: target.kind,
            file_stem: Self::name(target, runtime),
        };
        let plist = contents.join("Info.plist");
        info::write(&plist, &info::render(&id, marker)).map_err(|why| ShimError::Plist {
            path: plist.clone(),
            why,
        })?;
        // The title Finder, the Dock and Cmd+Tab show (`info`'s module docs).
        let strings = contents.join(info::LOCALIZED_STRINGS);
        if let Some(lproj) = strings.parent() {
            fs::create_dir_all(lproj).map_err(io_err("create", lproj))?;
        }
        info::write(&strings, &info::render_strings(&id)).map_err(|why| ShimError::Plist {
            path: strings.clone(),
            why,
        })?;
        let pkginfo = contents.join("PkgInfo");
        fs::write(&pkginfo, b"APPL????").map_err(io_err("write", &pkginfo))?;
        // The loader clone: from a read-only store tree it arrives 0555, so give it u+w before
        // codesign writes the signature into it (§5 rule 10).
        let exe = macos.join(&target.slug);
        // Clone the file itself even when the runtime's layout reaches it through a symlink: the
        // executable must be a regular file inside the bundle (its path gives the identity).
        let loader = fs::canonicalize(runtime.loader.as_path())
            .map_err(io_err("resolve", runtime.loader.as_path()))?;
        clonefile::clone_or_copy(&loader, &exe).map_err(io_err("clone", &loader))?;
        clonefile::make_writable(&exe, false).map_err(io_err("chmod", &exe))?;
        let link = macos.join("ntdll.so");
        std::os::unix::fs::symlink(runtime.ntdll.as_path(), &link)
            .map_err(io_err("link", &link))?;
        let icns_path = resources.join("AppIcon.icns");
        let bytes = icns::encode(icon).map_err(ShimError::Icon)?;
        fs::write(&icns_path, bytes).map_err(io_err("write", &icns_path))?;
        // Inside-out: the executable, then the bundle (which seals Info.plist and Resources).
        codesign::sign(
            &exe,
            &self.signing,
            &SignOptions {
                identifier: Some(&id.bundle_id),
                entitlements: None,
            },
        )?;
        codesign::sign(dir, &self.signing, &SignOptions::default())?;
        codesign::verify(dir, false)?;
        Ok(())
    }

    /// Makes sure the shim of `target` on `runtime` exists, is intact and is registered.
    pub fn ensure(
        &self,
        target: &ShimTarget,
        runtime: &InstalledRuntime,
        icon: Option<&IconImage>,
    ) -> Result<Ensured, ShimError> {
        self.ensure_with(target, runtime, icon, EnsureOptions::default())
    }

    /// Whether `ensure` would build `target`'s bundle without an icon of its own unless the caller
    /// passes one: there is no bundle yet, `ensure` would rebuild it for any reason (an older
    /// [`SHIM_SCHEMA`], a stale display name or strings table, a new runtime digest, damage, a bad
    /// signature: the rebuild keeps the game's icon only when the caller passes it again), or the
    /// bundle it would keep carries the placeholder. It runs the same check `ensure` keeps a
    /// bundle by (a few file reads and the in-process signature check, about 2 ms for an intact
    /// shim), so its answer is `ensure`'s. A caller with an icon for such a bundle passes
    /// [`EnsureOptions::refresh_identity`]: a shim with a placeholder gets its real icon once,
    /// and a rebuild for that costs what any other does (§11.2 "Stability").
    pub fn wants_icon(&self, target: &ShimTarget, runtime: &InstalledRuntime) -> bool {
        match self.inspect(&self.bundle_path(target, runtime), target, runtime) {
            Inspection::Keep { marker } => marker.icon_sha256 == placeholder_sha256(target),
            Inspection::Missing | Inspection::Replace(_) => true,
        }
    }

    /// [`ShimWriter::ensure`] with options.
    pub fn ensure_with(
        &self,
        target: &ShimTarget,
        runtime: &InstalledRuntime,
        icon: Option<&IconImage>,
        opts: EnsureOptions,
    ) -> Result<Ensured, ShimError> {
        if !self.root.is_absolute() {
            return Err(ShimError::InvalidTarget(format!(
                "the shims root {} is not absolute",
                self.root.display()
            )));
        }
        self.check_runtime(runtime)?;
        fs::create_dir_all(&self.root).map_err(io_err("create", &self.root))?;
        self.never_index()?;
        let name = Self::name(target, runtime);
        let _lock = self.lock(&name)?;
        self.sweep_builds(&name);
        let bundle = self.bundle_path(target, runtime);
        let shim = self.shim_ref(target, &bundle)?;
        let (icon_img, icon_sha) = icon_source(target, icon);

        let mut drift = Vec::new();
        let change = match self.inspect(&bundle, target, runtime) {
            Inspection::Keep { marker } => {
                if marker.title != target.title {
                    drift.push(Drift::Title {
                        bundle: marker.title.clone(),
                        wanted: target.title.clone(),
                    });
                }
                if marker.icon_sha256 != icon_sha {
                    drift.push(Drift::Icon);
                }
                if opts.refresh_identity && !drift.is_empty() {
                    Some(Change::Rebuilt("title or icon refresh".into()))
                } else {
                    None
                }
            }
            Inspection::Missing => Some(Change::Created),
            Inspection::Replace(why) => Some(Change::Rebuilt(why)),
        };
        let change = match change {
            None => Change::Unchanged,
            Some(c) => {
                let marker = self.marker(target, runtime, &icon_sha)?;
                let tmp = self.root.join(format!(
                    ".{name}.build-{}-{}",
                    std::process::id(),
                    wtm_sys::procinfo::now_micros()
                ));
                if let Err(e) = self.build(&tmp, target, runtime, &icon_img, &marker) {
                    let _ = Self::remove_tree(&tmp);
                    return Err(e);
                }
                let placed = if fs::symlink_metadata(&bundle).is_ok() {
                    renamex::swap(&tmp, &bundle).map_err(io_err("swap", &bundle))
                } else {
                    renamex::rename_excl(&tmp, &bundle).map_err(io_err("rename", &bundle))
                };
                // After a swap `tmp` holds the old bundle; after a failure, the new one.
                let _ = Self::remove_tree(&tmp);
                placed?;
                let _ = fs::remove_file(self.prewarm_marker(&bundle));
                drift.clear();
                c
            }
        };

        let mut registered = false;
        if let Some(r) = &self.registrar
            && (change != Change::Unchanged || !r.is_registered(&shim.bundle_id, &bundle))
        {
            r.register(&bundle).map_err(ShimError::Register)?;
            registered = true;
        }
        let cdhash = codesign::info(&bundle).ok().and_then(|i| i.cdhash);
        let prewarmed = self.prewarmed_as(&bundle, cdhash.as_deref());
        let prewarm = if prewarmed {
            None
        } else {
            Some(Prewarm::for_shim(&shim)?)
        };
        Ok(Ensured {
            prewarm,
            shim,
            change,
            drift,
            cdhash,
            registered,
        })
    }

    fn prewarmed_as(&self, bundle: &Path, cdhash: Option<&str>) -> bool {
        match (fs::read_to_string(self.prewarm_marker(bundle)), cdhash) {
            (Ok(m), Some(cd)) => m.trim() == cd,
            _ => false,
        }
    }

    /// Whether `shim` was pre-warmed in its current form.
    pub fn is_prewarmed(&self, shim: &ShimRef) -> bool {
        let b = shim.bundle.as_path();
        let cd = codesign::info(b).ok().and_then(|i| i.cdhash);
        self.prewarmed_as(b, cd.as_deref())
    }

    /// Records that `cmd /c exit` ran through `shim` (the hook's last step). Keyed by the
    /// bundle's cdhash, so a rebuilt shim is pre-warmed again.
    pub fn mark_prewarmed(&self, shim: &ShimRef) -> Result<(), ShimError> {
        let b = shim.bundle.as_path();
        let cd = codesign::info(b)?.cdhash.ok_or(CodesignError::Unsigned {
            path: b.to_path_buf(),
        })?;
        let p = self.prewarm_marker(b);
        fs::write(&p, format!("{cd}\n")).map_err(io_err("write", &p))
    }

    /// Full check of an existing shim, for `doctor` (no repair): the same rules `ensure` keeps a
    /// bundle by, plus its LaunchServices registration. `Ok(())` when intact.
    pub fn verify(&self, target: &ShimTarget, runtime: &InstalledRuntime) -> Result<(), String> {
        let bundle = self.bundle_path(target, runtime);
        match self.inspect(&bundle, target, runtime) {
            Inspection::Keep { .. } => {}
            Inspection::Missing => return Err(format!("{} is missing", bundle.display())),
            Inspection::Replace(why) => return Err(why),
        }
        if let Some(r) = &self.registrar
            && !r.is_registered(&self.bundle_id(target), &bundle)
        {
            return Err("not registered with LaunchServices".into());
        }
        Ok(())
    }

    /// Unregisters, then deletes a shim (and its pre-warm record). Missing is fine, but a
    /// missing bundle is still unregistered by its path: LaunchServices keeps a deleted bundle
    /// registered, so a caller that deleted the directory first (a case directory going away)
    /// would otherwise leave the bundle id registered at a path that no longer exists. When
    /// unregistering an existing bundle fails, it is not deleted, so the error never turns
    /// into such a stale registration.
    pub fn remove(&self, bundle: &Path) -> Result<(), ShimError> {
        let present = fs::symlink_metadata(bundle).is_ok();
        if let Some(r) = &self.registrar {
            match r.unregister(bundle) {
                Ok(()) => {}
                // Not registered (never, or already forgotten): `lsregister -u` cannot scan the
                // path (-10814). Nothing is left to forget. For a bundle that is gone, any exit
                // status of the tool counts as that; a timeout never does.
                Err(e)
                    if lsregister::is_not_registered(&e)
                        || (!present && matches!(e, ToolError::Failed { .. })) => {}
                Err(e) => return Err(ShimError::Register(e)),
            }
        }
        if present {
            Self::remove_tree(bundle)?;
        }
        let _ = fs::remove_file(self.prewarm_marker(bundle));
        Ok(())
    }

    /// The shims of this root that LaunchServices still lists although their bundle is gone
    /// ([`stale_registrations`] over this root).
    pub fn stale_registrations(&self) -> Result<Vec<PathBuf>, ShimError> {
        stale_registrations(std::slice::from_ref(&self.root))
    }

    /// Removes `target`'s shims for other runtimes than `keep` (after a runtime migration; the
    /// caller makes sure no session runs on them). Returns what was removed.
    pub fn prune(
        &self,
        target: &ShimTarget,
        keep: &InstalledRuntime,
    ) -> Result<Vec<PathBuf>, ShimError> {
        let keep_path = self.bundle_path(target, keep);
        let mut removed = Vec::new();
        for (name, bundle) in self.bundles_of(&target.slug)? {
            if bundle != keep_path {
                let _lock = self.lock(&name)?;
                self.remove(&bundle)?;
                removed.push(bundle);
            }
        }
        Ok(removed)
    }

    /// Removes the shims of the game `slug` on every runtime (the game left the library; the
    /// caller makes sure no session runs on them). Returns what was removed. `steam-client` is
    /// reserved, as in [`ShimTarget::game`]: its shims are the Steam client's, never a game's.
    pub fn remove_game(&self, slug: &str) -> Result<Vec<PathBuf>, ShimError> {
        if slug == STEAM_CLIENT_SLUG {
            return Err(ShimError::InvalidTarget(format!(
                "the slug {slug:?} is reserved for the Steam client's shim"
            )));
        }
        let mut removed = Vec::new();
        for (name, bundle) in self.bundles_of(slug)? {
            let _lock = self.lock(&name)?;
            self.remove(&bundle)?;
            removed.push(bundle);
        }
        Ok(removed)
    }

    /// The shims of `slug` in this root, one per runtime: `<slug>-<rt8>.app`, with the name
    /// their lock takes.
    fn bundles_of(&self, slug: &str) -> Result<Vec<(String, PathBuf)>, ShimError> {
        let rd = match fs::read_dir(&self.root) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err("read", &self.root)(e)),
        };
        let mut found = Vec::new();
        for e in rd.flatten() {
            let path = e.path();
            if is_shim_of(&path, slug) {
                let n = e.file_name().to_string_lossy().into_owned();
                found.push((n.trim_end_matches(".app").to_owned(), path));
            }
        }
        Ok(found)
    }
}

/// Whether `bundle` is a shim of `slug`, on any runtime: its name is `<slug>-<8 hex>.app`.
pub fn is_shim_of(bundle: &Path, slug: &str) -> bool {
    bundle
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix(slug))
        .and_then(|r| r.strip_prefix('-'))
        .and_then(|r| r.strip_suffix(".app"))
        .is_some_and(|rt8| rt8.len() == 8 && rt8.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A shim bundle in the LaunchServices database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub path: PathBuf,
    /// Whether the bundle directory still exists. `false` is a stale registration.
    pub exists: bool,
}

/// The shim bundles among `dumped` (bundle paths from `lsregister -dump`) that lie under one of
/// `roots`: `<name>.app` directly in a root (a writer's own root), or directly in a directory
/// named `shims` below a root (`$DATA` → `$DATA/shims/…`; `$DEV` → `$DEV/home/shims/…`,
/// `$DEV/it/<run>/<case>/shims/…`, `…/data/shims/…`). A root is matched as given and resolved
/// (the database holds resolved paths; a root that is gone, like a deleted case directory, is
/// resolved through its nearest existing ancestor). Build directories (`.<name>.build-…`) are
/// never matched.
pub fn shim_registrations(dumped: &[PathBuf], roots: &[PathBuf]) -> Vec<Registration> {
    let mut roots_both: Vec<PathBuf> = Vec::new();
    for r in roots {
        roots_both.push(r.clone());
        if let Some(c) = resolved(r)
            && c != *r
        {
            roots_both.push(c);
        }
    }
    let mut out: Vec<Registration> = dumped
        .iter()
        .filter(|p| {
            let named_app = p
                .file_name()
                .map(|n| n.to_string_lossy())
                .is_some_and(|n| n.ends_with(".app") && !n.starts_with('.'));
            let Some(parent) = p.parent() else {
                return false;
            };
            named_app
                && roots_both.iter().any(|r| {
                    parent == r
                        || (parent.file_name().is_some_and(|n| n == "shims")
                            && parent.starts_with(r))
                })
        })
        .map(|p| Registration {
            path: p.clone(),
            exists: fs::symlink_metadata(p).is_ok(),
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out.dedup();
    out
}

/// `p` with symlinks resolved, through its nearest existing ancestor when `p` does not exist.
fn resolved(p: &Path) -> Option<PathBuf> {
    let mut rest = Vec::new();
    let mut cur = p;
    loop {
        if let Ok(mut out) = fs::canonicalize(cur) {
            out.extend(rest.iter().rev());
            return Some(out);
        }
        rest.push(cur.file_name()?);
        cur = cur.parent()?;
    }
}

/// The shim bundles LaunchServices has registered under `roots` ([`shim_registrations`] over
/// one bounded `lsregister -dump`, about 1.6 s).
pub fn registrations(roots: &[PathBuf]) -> Result<Vec<Registration>, ShimError> {
    let dumped = lsregister::dump_bundle_paths().map_err(ShimError::Register)?;
    Ok(shim_registrations(&dumped, roots))
}

/// The shim bundles LaunchServices still lists under `roots` although their directory is gone:
/// stale registrations, the leak of a shim deleted before it was unregistered. For `doctor`, the
/// roots are the data root and, outside production, `$DEV`. `lsregister -u <path>`
/// (`wtm_sys::lsregister::unregister`) forgets each one; a writer's `remove` does the same.
pub fn stale_registrations(roots: &[PathBuf]) -> Result<Vec<PathBuf>, ShimError> {
    Ok(registrations(roots)?
        .into_iter()
        .filter(|r| !r.exists)
        .map(|r| r.path)
        .collect())
}

#[cfg(test)]
mod tests;
