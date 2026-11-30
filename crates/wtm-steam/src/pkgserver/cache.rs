//! `steam/pkgcache/<build>/`: the pinned client's packages, verified against the manifest's
//! `sha2`/`sha2vz` (ARCHITECTURE §5, §12.2 step 9; hard rule 3).
//!
//! - **Content routing.** [`PkgCache::routes`] hashes every regular file in the cache and routes a
//!   request name only to a file whose sha256 equals that name's digest in the manifest. Names do
//!   not matter: the manifest's alias `steam_win64.zip.vz.<h>` (same bytes as the realm package
//!   `steam_win64_steamrow.zip.vz.<h>`) is served from the one verified file, with no copy.
//! - **Pre-fetch** ([`PkgCache::prefetch`]) fills the cache before the server starts. Per
//!   package, the first source that has its preferred variant wins:
//!   1. the cache itself (any file with the right digest);
//!   2. a *seed* directory (`$DEV/downloads/steam-client-pinned/<build>` in development), cloned
//!      with `cp -c` (APFS, no extra disk) and re-hashed after the clone;
//!   3. Valve's CDN, `https://client-update.steamstatic.com/<name>`, streamed to `<name>.part`,
//!      hashed as it arrives and renamed into place only when the digest matches.
//!
//!   A file that fails its digest is deleted, never served.

use super::manifest::{ClientManifest, MANIFEST_NAME, Variant, safe_name};
use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wtm_model::{CoreError, Digest, JobCx, async_trait};

/// Valve's package CDN (the upstream the research names, §12.2 step 9).
pub const VALVE_CDN: &str = "https://client-update.steamstatic.com/";

/// One routable request name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub file: PathBuf,
    pub size: u64,
}

/// What the server answers: the manifest (from memory, byte for byte) and the verified files.
#[derive(Debug, Clone)]
pub struct RouteTable {
    pub version: u32,
    pub manifest: Arc<Vec<u8>>,
    pub files: BTreeMap<String, Route>,
    /// `(request name, file it is served from)` where the two differ.
    pub aliases: Vec<(String, String)>,
    pub packages: u32,
    /// Package paths with no verified variant (the server refuses to start with any).
    pub missing: Vec<String>,
}

impl RouteTable {
    /// The file served for a request name; `None` for anything not routable.
    pub fn file(&self, name: &str) -> Option<&Route> {
        self.files.get(name)
    }

    /// Bytes behind every distinct routed file.
    pub fn bytes(&self) -> u64 {
        let mut seen = std::collections::BTreeSet::new();
        self.files
            .values()
            .filter(|r| seen.insert(r.file.clone()))
            .map(|r| r.size)
            .sum()
    }
}

/// How pre-fetching went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrefetchReport {
    /// Packages already in the cache.
    pub cached: u32,
    /// Packages cloned from a seed directory.
    pub seeded: u32,
    /// Packages downloaded from the CDN.
    pub downloaded: u32,
    pub bytes_downloaded: u64,
}

/// Downloads one package to a file (the CDN step of pre-fetch).
#[async_trait]
pub trait PackageFetcher: Send + Sync {
    /// Streams `url` into `dest` (created or truncated) and returns the sha256 and size of what
    /// it wrote. Bounded: a stalled transfer fails.
    async fn fetch(&self, url: &str, dest: &Path, cx: &JobCx) -> Result<(Digest, u64), CoreError>;
}

/// The pkgcache of one client build.
#[derive(Debug, Clone)]
pub struct PkgCache {
    dir: PathBuf,
}

/// Where pre-fetch may look.
#[derive(Clone)]
pub struct PrefetchSources {
    /// Directories whose files are matched by digest and cloned (dev: the spike's downloads).
    pub seeds: Vec<PathBuf>,
    /// The CDN base URL (ends with `/`); `None` forbids downloading (offline).
    pub cdn: Option<String>,
    pub fetcher: Arc<dyn PackageFetcher>,
}

impl std::fmt::Debug for PrefetchSources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrefetchSources")
            .field("seeds", &self.seeds)
            .field("cdn", &self.cdn)
            .finish_non_exhaustive()
    }
}

fn io_err(what: &str, p: &Path, e: std::io::Error) -> CoreError {
    CoreError::internal(format!("{what} {}: {e}", p.display()))
}

/// sha256 and size of a file (blocking).
pub fn sha256_file(path: &Path) -> std::io::Result<(Digest, u64)> {
    use sha2::Digest as _;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf)?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
    Ok((Digest(h.finalize().into()), n))
}

/// Every regular file directly in `dir` (no dot files, no `.part`, no symlinks), by digest.
fn index_dir(dir: &Path) -> std::io::Result<BTreeMap<Digest, (PathBuf, u64)>> {
    let mut out = BTreeMap::new();
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name.ends_with(".part") || name == MANIFEST_NAME {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let (d, n) = sha256_file(&p)?;
        out.entry(d).or_insert((p, n));
    }
    Ok(out)
}

impl PkgCache {
    /// `<cache_root>/<build>` (`$DATA/steam/pkgcache/<build>`).
    pub fn new(cache_root: &Path, build: u32) -> PkgCache {
        PkgCache {
            dir: cache_root.join(build.to_string()),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The route table over what is in the cache now (blocking: hashes every file).
    pub fn routes(&self, m: &ClientManifest) -> Result<RouteTable, CoreError> {
        let by_sha = index_dir(&self.dir).map_err(|e| io_err("index", &self.dir, e))?;
        let mut files = BTreeMap::new();
        let mut aliases = Vec::new();
        let mut missing = Vec::new();
        for p in &m.packages {
            let mut routed = false;
            for v in &p.variants {
                if let Some((path, size)) = by_sha.get(&v.sha256) {
                    let file_name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if file_name != v.name {
                        aliases.push((v.name.clone(), file_name));
                    }
                    files.insert(
                        v.name.clone(),
                        Route {
                            file: path.clone(),
                            size: *size,
                        },
                    );
                    routed = true;
                }
            }
            if !routed {
                missing.push(p.path.clone());
            }
        }
        Ok(RouteTable {
            version: m.version,
            manifest: Arc::new(m.bytes().to_vec()),
            files,
            aliases,
            packages: u32::try_from(m.packages.len()).unwrap_or(u32::MAX),
            missing,
        })
    }

    /// Fills the cache so every package has a verified variant (see the module docs). Fails with
    /// `Integrity` when a source delivers the wrong bytes and no other source has them, and with
    /// `Network` when downloading is needed but not allowed or fails.
    pub async fn prefetch(
        &self,
        m: &ClientManifest,
        src: &PrefetchSources,
        cx: &JobCx,
    ) -> Result<PrefetchReport, CoreError> {
        let dir = self.dir.clone();
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| io_err("mkdir", &dir, e))?;
        clean_parts(&dir);
        let have = {
            let dir = dir.clone();
            blocking(move || index_dir(&dir).map_err(|e| io_err("index", &dir, e))).await?
        };
        let mut report = PrefetchReport::default();
        let mut wanted: Vec<&Variant> = Vec::new();
        for p in &m.packages {
            if p.variants.iter().any(|v| have.contains_key(&v.sha256)) {
                report.cached += 1;
            } else if !wanted.iter().any(|w| w.sha256 == p.preferred().sha256) {
                wanted.push(p.preferred());
            } else {
                // An alias of a package fetched just above: it is routed from the same file.
                report.cached += 1;
            }
        }
        if wanted.is_empty() {
            return Ok(report);
        }
        let seeds = {
            let seeds = src.seeds.clone();
            blocking(move || {
                let mut all = BTreeMap::new();
                for s in &seeds {
                    // A missing or unreadable seed is simply not a source.
                    if let Ok(ix) = index_dir(s) {
                        for (d, v) in ix {
                            all.entry(d).or_insert(v);
                        }
                    }
                }
                Ok(all)
            })
            .await?
        };
        let total = wanted.len();
        for (i, v) in wanted.into_iter().enumerate() {
            cx.check_cancelled()?;
            cx.progress.step(
                u16::try_from(i + 1).unwrap_or(u16::MAX),
                u16::try_from(total).unwrap_or(u16::MAX),
                &format!("client package {}", v.name),
            );
            let dest = dir.join(&v.name);
            if let Some((seed, _)) = seeds.get(&v.sha256)
                && clone_verified(seed, &dest, v).await.is_ok()
            {
                report.seeded += 1;
                continue;
            }
            let Some(cdn) = &src.cdn else {
                return Err(CoreError::network(format!(
                    "client package {} is not cached and downloading is off",
                    v.name
                )));
            };
            if !safe_name(&v.name) {
                return Err(CoreError::integrity(format!(
                    "unsafe package name {}",
                    v.name
                )));
            }
            let part = dir.join(format!("{}.part", v.name));
            let url = format!("{cdn}{}", v.name);
            let got = src.fetcher.fetch(&url, &part, cx).await;
            let (digest, size) = match got {
                Ok(x) => x,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&part).await;
                    return Err(e);
                }
            };
            if digest != v.sha256 {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(CoreError::integrity(format!(
                    "{url}: sha256 {digest} does not match the manifest's {}",
                    v.sha256
                )));
            }
            finish(&part, &dest).await?;
            report.downloaded += 1;
            report.bytes_downloaded += size;
        }
        Ok(report)
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::internal(format!("blocking task: {e}")))?
}

/// Removes `*.part` leftovers of an interrupted pre-fetch.
fn clean_parts(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().ends_with(".part") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Clones `src` to `dest.part` (`cp -c`: APFS clone, falling back to a copy), re-hashes the
/// clone, and renames it into place. The source was hashed already; the clone is hashed again so
/// a file swapped in between is never served.
async fn clone_verified(src: &Path, dest: &Path, v: &Variant) -> Result<(), CoreError> {
    let part = PathBuf::from(format!("{}.part", dest.display()));
    let _ = tokio::fs::remove_file(&part).await;
    let mut cmd = tokio::process::Command::new("/bin/cp");
    cmd.arg("-c")
        .arg(src)
        .arg(&part)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(120), cmd.status())
        .await
        .map_err(|_| CoreError::timeout(format!("cp -c {}", src.display())))?
        .map_err(|e| io_err("cp -c", src, e))?;
    if !status.success() {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(CoreError::internal(format!(
            "cp -c {} failed ({status})",
            src.display()
        )));
    }
    let p2 = part.clone();
    let (d, _) = blocking(move || sha256_file(&p2).map_err(|e| io_err("hash", &p2, e))).await?;
    if d != v.sha256 {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(CoreError::integrity(format!(
            "{}: sha256 {d} does not match {}",
            src.display(),
            v.sha256
        )));
    }
    finish(&part, dest).await
}

/// Makes `part` read-only and renames it to `dest`.
async fn finish(part: &Path, dest: &Path) -> Result<(), CoreError> {
    use std::os::unix::fs::PermissionsExt as _;
    tokio::fs::set_permissions(part, std::fs::Permissions::from_mode(0o444))
        .await
        .map_err(|e| io_err("chmod", part, e))?;
    tokio::fs::rename(part, dest)
        .await
        .map_err(|e| io_err("rename", part, e))
}

/// The CDN downloader: reqwest, HTTPS only to the given base, a connect timeout and a stall
/// timeout per chunk, cancellable.
#[derive(Debug, Clone)]
pub struct HttpFetcher {
    client: reqwest::Client,
    stall: Duration,
}

impl HttpFetcher {
    pub fn new() -> Result<HttpFetcher, CoreError> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .user_agent(concat!("wintomac/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| CoreError::internal(format!("http client: {e}")))?;
        Ok(HttpFetcher {
            client,
            stall: Duration::from_secs(60),
        })
    }
}

#[async_trait]
impl PackageFetcher for HttpFetcher {
    async fn fetch(&self, url: &str, dest: &Path, cx: &JobCx) -> Result<(Digest, u64), CoreError> {
        use sha2::Digest as _;
        use tokio::io::AsyncWriteExt as _;
        let send = self.client.get(url).send();
        let resp = tokio::select! {
            () = cx.cancel.cancelled() => return Err(CoreError::cancelled()),
            r = tokio::time::timeout(self.stall, send) => r,
        }
        .map_err(|_| CoreError::network(format!("{url}: no response")))?
        .map_err(|e| CoreError::network(format!("{url}: {e}")))?;
        if !resp.status().is_success() {
            return Err(CoreError::network(format!("{url}: HTTP {}", resp.status())));
        }
        let mut resp = resp;
        let mut f = tokio::fs::File::create(dest)
            .await
            .map_err(|e| io_err("create", dest, e))?;
        let mut h = sha2::Sha256::new();
        let mut n = 0u64;
        loop {
            let chunk = tokio::select! {
                () = cx.cancel.cancelled() => return Err(CoreError::cancelled()),
                c = tokio::time::timeout(self.stall, resp.chunk()) => c,
            }
            .map_err(|_| CoreError::network(format!("{url}: stalled")))?
            .map_err(|e| CoreError::network(format!("{url}: {e}")))?;
            let Some(chunk) = chunk else { break };
            h.update(&chunk);
            n += chunk.len() as u64;
            f.write_all(&chunk)
                .await
                .map_err(|e| io_err("write", dest, e))?;
            cx.progress.bytes("download", n, resp.content_length());
        }
        f.flush().await.map_err(|e| io_err("flush", dest, e))?;
        f.sync_all().await.map_err(|e| io_err("sync", dest, e))?;
        Ok((Digest(h.finalize().into()), n))
    }
}
