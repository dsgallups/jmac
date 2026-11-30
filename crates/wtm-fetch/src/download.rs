//! Resumable download (ARCHITECTURE §8.1 steps 2 and 3).
//!
//! - **Where.** `downloads/<sha256>.part`, plus `<sha256>.part.json` holding the URL and the
//!   validator (ETag, else Last-Modified) the bytes came with. A verified archive is renamed to
//!   `downloads/<sha256>.archive`.
//! - **Resume.** With a non-empty `.part` and a validator, the request carries
//!   `Range: bytes=<len>-` and `If-Range: <validator>`. `206` with a matching `Content-Range`
//!   appends; `200` (the resource changed, or the server ignores ranges) starts over; `416` with
//!   the full size on disk means it is complete.
//! - **Hash while streaming.** A resumed download hashes the bytes already on disk once, then
//!   every chunk as it arrives; the archive is never read twice.
//! - **URLs in order** (upstream first, then mirrors). Transient failures (connection errors,
//!   timeouts, a dropped body, `408`, `429`, `5xx`) retry the same URL with exponential backoff;
//!   other statuses (`404`, `403`, …) move on to the next URL at once.
//! - **Verify** (step 3): size and sha256 must equal the catalog; on a mismatch the `.part` is
//!   deleted and the next URL is tried. A body longer than the pinned size is cut off at once.
//! - **Cancellation** stops between chunks and keeps the `.part` for a later resume.
//! - **Off the async threads.** Received chunks are buffered (1 MiB) and written, synced and
//!   renamed in `spawn_blocking`; only the network reads run on the runtime.

use crate::error::{FetchError, Result};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_model::catalog::ArchiveSpec;
use wtm_model::{CancellationToken, Digest};
use wtm_store::Paths;

/// How many received bytes are buffered before one write to the `.part`.
const WRITE_BUF: usize = 1 << 20;

/// Runs blocking file work off the async threads.
async fn run_blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| FetchError::io("download task", std::io::Error::other(e.to_string())))?
}

/// The open `.part`: chunks are buffered and written out in `spawn_blocking`.
struct PartWriter {
    file: Option<fs::File>,
    buf: Vec<u8>,
    path: PathBuf,
}

impl PartWriter {
    /// Opens `path` (creating it), cut to `start` bytes and positioned at its end.
    async fn open(path: &Path, start: u64) -> Result<PartWriter> {
        let p = path.to_path_buf();
        let file = run_blocking(move || {
            let mut f = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(&p)
                .map_err(|e| FetchError::io(&p, e))?;
            f.set_len(start).map_err(|e| FetchError::io(&p, e))?;
            f.seek(std::io::SeekFrom::Start(start))
                .map_err(|e| FetchError::io(&p, e))?;
            Ok(f)
        })
        .await?;
        Ok(PartWriter {
            file: Some(file),
            buf: Vec::with_capacity(WRITE_BUF),
            path: path.to_path_buf(),
        })
    }

    /// Buffers `bytes`; `true` when the buffer was written out (the bytes are on disk).
    async fn push(&mut self, bytes: &[u8]) -> Result<bool> {
        self.buf.extend_from_slice(bytes);
        if self.buf.len() < WRITE_BUF {
            return Ok(false);
        }
        self.flush(false).await?;
        Ok(true)
    }

    /// Writes the buffer out; with `sync`, `fsync`s the file too.
    async fn flush(&mut self, sync: bool) -> Result<()> {
        let mut file = self.file.take().ok_or_else(|| {
            FetchError::io(&self.path, std::io::Error::other("the part file is closed"))
        })?;
        let mut buf = std::mem::take(&mut self.buf);
        let p = self.path.clone();
        let (file, buf) = run_blocking(move || {
            crate::write_all(&mut file, &p, &buf).map_err(|e| FetchError::io(&p, e))?;
            if sync {
                file.sync_all().map_err(|e| FetchError::io(&p, e))?;
            }
            buf.clear();
            Ok((file, buf))
        })
        .await?;
        self.file = Some(file);
        self.buf = buf;
        Ok(())
    }
}

/// Fetch tuning.
#[derive(Debug, Clone)]
pub struct FetchOptions {
    /// Tries per URL for transient failures.
    pub attempts_per_url: u32,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    pub connect_timeout: Duration,
    /// Longest silence between two chunks.
    pub read_timeout: Duration,
}

impl Default for FetchOptions {
    fn default() -> FetchOptions {
        FetchOptions {
            attempts_per_url: 4,
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(30),
            read_timeout: Duration::from_secs(60),
        }
    }
}

/// A verified archive in `downloads/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    /// `downloads/<sha256>.archive`.
    pub path: PathBuf,
    /// Bytes downloaded by this call (0 when resuming found everything on disk).
    pub bytes: u64,
    /// The URL that delivered the last bytes.
    pub url: String,
}

/// What `<sha256>.part.json` records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PartMeta {
    url: String,
    etag: Option<String>,
    last_modified: Option<String>,
}

impl PartMeta {
    fn validator(&self) -> Option<&str> {
        self.etag
            .as_deref()
            .filter(|e| !e.starts_with("W/"))
            .or(self.last_modified.as_deref())
    }
}

/// How one attempt ended.
enum Attempt {
    /// The `.part` holds `size` bytes; `digest` when they were hashed on the way.
    Complete {
        fetched: u64,
        digest: Option<Digest>,
    },
    Retry(FetchError, u64),
    NextUrl(FetchError, u64),
}

/// The downloader.
#[derive(Debug, Clone)]
pub struct Fetcher {
    client: reqwest::Client,
    opts: FetchOptions,
}

impl Fetcher {
    pub fn new(opts: FetchOptions) -> Result<Fetcher> {
        let client = reqwest::Client::builder()
            .connect_timeout(opts.connect_timeout)
            .read_timeout(opts.read_timeout)
            .user_agent(concat!("wintomac/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| FetchError::Network {
                url: String::new(),
                why: format!("HTTP client: {e}"),
            })?;
        Ok(Fetcher { client, opts })
    }

    /// Downloads and verifies `spec` into `downloads/<sha256>.archive` (steps 2 and 3).
    /// `progress(done, total)` follows the bytes on disk.
    pub async fn fetch(
        &self,
        spec: &ArchiveSpec,
        paths: &Paths,
        cancel: &CancellationToken,
        progress: &(dyn Fn(u64, u64) + Send + Sync),
    ) -> Result<Fetched> {
        let hex = spec.sha256.to_hex();
        let part = paths.download_part(&hex);
        let meta = paths.download_part_meta(&hex);
        let archive = paths.download_archive(&hex);
        wtm_store::fsutil::ensure_dir(&paths.downloads())?;
        let mut errors = Vec::new();
        let mut total_fetched = 0u64;
        for url in &spec.urls {
            for attempt in 0..self.opts.attempts_per_url.max(1) {
                if cancel.is_cancelled() {
                    return Err(FetchError::Cancelled);
                }
                if attempt > 0 {
                    let wait = self
                        .opts
                        .backoff_base
                        .saturating_mul(1 << (attempt - 1).min(16))
                        .min(self.opts.backoff_max);
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(FetchError::Cancelled),
                        _ = tokio::time::sleep(wait) => {}
                    }
                }
                match self
                    .attempt(url, spec, &part, &meta, cancel, progress)
                    .await?
                {
                    Attempt::Complete { fetched, digest } => {
                        total_fetched += fetched;
                        let (digest, size) = match digest {
                            Some(d) => (d, file_len(&part)?),
                            None => sha256_blocking(part.clone()).await?,
                        };
                        if size != spec.size || digest != spec.sha256 {
                            let e = if size != spec.size {
                                FetchError::Size {
                                    url: url.clone(),
                                    got: size,
                                    want: spec.size,
                                }
                            } else {
                                FetchError::Digest {
                                    url: url.clone(),
                                    got: digest.to_hex(),
                                    want: spec.sha256.to_hex(),
                                }
                            };
                            errors.push(e.to_string());
                            remove(&part)?;
                            remove(&meta)?;
                            break;
                        }
                        failpoint!("fetch::before_rename");
                        {
                            let (part, archive, meta, dir) = (
                                part.clone(),
                                archive.clone(),
                                meta.clone(),
                                paths.downloads(),
                            );
                            run_blocking(move || {
                                fs::rename(&part, &archive)
                                    .map_err(|e| FetchError::io(&archive, e))?;
                                wtm_store::fsutil::fsync_dir(&dir)?;
                                remove(&meta)
                            })
                            .await?;
                        }
                        return Ok(Fetched {
                            path: archive,
                            bytes: total_fetched,
                            url: url.clone(),
                        });
                    }
                    Attempt::Retry(e, fetched) => {
                        total_fetched += fetched;
                        errors.push(e.to_string());
                    }
                    Attempt::NextUrl(e, fetched) => {
                        total_fetched += fetched;
                        errors.push(e.to_string());
                        break;
                    }
                }
            }
        }
        Err(FetchError::AllUrlsFailed(errors))
    }

    async fn attempt(
        &self,
        url: &str,
        spec: &ArchiveSpec,
        part: &Path,
        meta_path: &Path,
        cancel: &CancellationToken,
        progress: &(dyn Fn(u64, u64) + Send + Sync),
    ) -> Result<Attempt> {
        let mut have = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        let meta: Option<PartMeta> = fs::read(meta_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        let validator = meta.as_ref().and_then(|m| m.validator().map(str::to_owned));
        if have > spec.size || (have > 0 && validator.is_none()) {
            truncate(part)?;
            have = 0;
        }
        let mut req = self.client.get(url);
        if have > 0
            && let Some(v) = &validator
        {
            req = req
                .header(RANGE, format!("bytes={have}-"))
                .header(IF_RANGE, v.as_str());
        }
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(FetchError::Cancelled),
            r = req.send() => r,
        };
        let mut resp = match resp {
            Ok(r) => r,
            Err(e) => {
                return Ok(Attempt::Retry(
                    FetchError::Network {
                        url: url.to_owned(),
                        why: e.to_string(),
                    },
                    0,
                ));
            }
        };
        let status = resp.status();
        let header = |name| {
            resp.headers()
                .get(name)
                .and_then(|v: &reqwest::header::HeaderValue| v.to_str().ok())
                .map(str::to_owned)
        };
        let etag = header(ETAG);
        let last_modified = header(LAST_MODIFIED);
        let content_range = header(CONTENT_RANGE);
        let start = match status {
            StatusCode::PARTIAL_CONTENT if have > 0 => {
                if content_range_start(content_range.as_deref()) != Some(have) {
                    truncate(part)?;
                    return Ok(Attempt::Retry(
                        FetchError::Network {
                            url: url.to_owned(),
                            why: format!("unexpected Content-Range {content_range:?}"),
                        },
                        0,
                    ));
                }
                have
            }
            StatusCode::OK => 0,
            StatusCode::RANGE_NOT_SATISFIABLE if have == spec.size => {
                return Ok(Attempt::Complete {
                    fetched: 0,
                    digest: None,
                });
            }
            s if s == StatusCode::RANGE_NOT_SATISFIABLE => {
                truncate(part)?;
                return Ok(Attempt::Retry(status_error(url, s), 0));
            }
            s if s.is_server_error()
                || s == StatusCode::TOO_MANY_REQUESTS
                || s == StatusCode::REQUEST_TIMEOUT =>
            {
                return Ok(Attempt::Retry(status_error(url, s), 0));
            }
            s => return Ok(Attempt::NextUrl(status_error(url, s), 0)),
        };
        // The validator for the next resume: the new one if the server sent one, else the old.
        let new_meta = PartMeta {
            url: url.to_owned(),
            etag: etag.or_else(|| meta.as_ref().and_then(|m| m.etag.clone())),
            last_modified: last_modified
                .or_else(|| meta.as_ref().and_then(|m| m.last_modified.clone())),
        };
        let meta_json = serde_json::to_vec(&new_meta)
            .map_err(|e| FetchError::io(meta_path, std::io::Error::other(e)))?;
        {
            let meta_path = meta_path.to_path_buf();
            run_blocking(move || {
                Ok(wtm_store::fsutil::atomic_write(
                    &meta_path, &meta_json, 0o644,
                )?)
            })
            .await?;
        }

        let mut hasher = if start > 0 {
            hash_prefix(part.to_path_buf(), start).await?
        } else {
            Sha256::new()
        };
        let mut file = PartWriter::open(part, start).await?;
        // Received so far (`start` plus the chunks, some of them still in the buffer).
        let mut on_disk = start;
        let mut fetched = 0u64;
        // `fetch::drop_after_bytes` (T3n): this attempt's body ends after that many bytes.
        let drop_at = drop_after_bytes();
        progress(on_disk, spec.size);
        loop {
            let chunk = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = file.flush(true).await;
                    return Err(FetchError::Cancelled);
                }
                c = resp.chunk() => c,
            };
            match chunk {
                Ok(Some(mut bytes)) => {
                    let dropped = match drop_at {
                        Some(n) if fetched + bytes.len() as u64 >= n => {
                            bytes.truncate(usize::try_from(n - fetched).unwrap_or(usize::MAX));
                            true
                        }
                        _ => false,
                    };
                    if on_disk + bytes.len() as u64 > spec.size {
                        drop(file);
                        truncate(part)?;
                        return Ok(Attempt::NextUrl(
                            FetchError::Size {
                                url: url.to_owned(),
                                got: on_disk + bytes.len() as u64,
                                want: spec.size,
                            },
                            fetched + bytes.len() as u64,
                        ));
                    }
                    let written = file.push(&bytes).await?;
                    hasher.update(&bytes);
                    on_disk += bytes.len() as u64;
                    fetched += bytes.len() as u64;
                    progress(on_disk, spec.size);
                    if written {
                        failpoint!("fetch::chunk_written");
                    }
                    if dropped && on_disk < spec.size {
                        // As a dropped connection: keep what arrived, resume after it.
                        #[cfg(feature = "failpoints")]
                        crate::failpoints::note_drop();
                        file.flush(true).await?;
                        return Ok(Attempt::Retry(
                            FetchError::Network {
                                url: url.to_owned(),
                                why: format!(
                                    "body: connection dropped after {fetched} bytes \
                                     ({})",
                                    crate::DROP_AFTER_BYTES
                                ),
                            },
                            fetched,
                        ));
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    // Keep what arrived: the next attempt resumes after it.
                    file.flush(true).await?;
                    return Ok(Attempt::Retry(
                        FetchError::Network {
                            url: url.to_owned(),
                            why: format!("body: {e}"),
                        },
                        fetched,
                    ));
                }
            }
        }
        file.flush(true).await?;
        if on_disk < spec.size {
            return Ok(Attempt::Retry(
                FetchError::Network {
                    url: url.to_owned(),
                    why: format!("connection closed after {on_disk} of {} bytes", spec.size),
                },
                fetched,
            ));
        }
        Ok(Attempt::Complete {
            fetched,
            digest: Some(wtm_store::tree::to_digest(hasher)),
        })
    }
}

/// The byte count `fetch::drop_after_bytes` is configured with (`return(<bytes>)`), read once per
/// attempt; `None` when it is not configured or has no count ([`crate::DROP_AFTER_BYTES`]).
#[cfg(feature = "failpoints")]
fn drop_after_bytes() -> Option<u64> {
    fail::eval(crate::DROP_AFTER_BYTES, |arg| {
        arg.and_then(|s| s.trim().parse::<u64>().ok())
    })
    .flatten()
}

#[cfg(not(feature = "failpoints"))]
fn drop_after_bytes() -> Option<u64> {
    None
}

fn status_error(url: &str, s: StatusCode) -> FetchError {
    FetchError::Status {
        url: url.to_owned(),
        status: s.as_u16(),
    }
}

/// `bytes <start>-<end>/<total>` → `start`.
fn content_range_start(v: Option<&str>) -> Option<u64> {
    let rest = v?.trim().strip_prefix("bytes ")?;
    rest.split('-').next()?.trim().parse().ok()
}

fn file_len(p: &Path) -> Result<u64> {
    fs::metadata(p)
        .map(|m| m.len())
        .map_err(|e| FetchError::io(p, e))
}

fn truncate(p: &Path) -> Result<()> {
    match OpenOptions::new().write(true).open(p) {
        Ok(f) => f.set_len(0).map_err(|e| FetchError::io(p, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(FetchError::io(p, e)),
    }
}

fn remove(p: &Path) -> Result<()> {
    match fs::remove_file(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(FetchError::io(p, e)),
    }
}

/// Hashes the first `len` bytes of `path` (a resumed `.part`).
async fn hash_prefix(path: PathBuf, len: u64) -> Result<Sha256> {
    tokio::task::spawn_blocking(move || {
        let f = fs::File::open(&path).map_err(|e| FetchError::io(&path, e))?;
        let mut r = f.take(len);
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = r.read(&mut buf).map_err(|e| FetchError::io(&path, e))?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(h)
    })
    .await
    .map_err(|e| FetchError::io("hash task", std::io::Error::other(e.to_string())))?
}

/// sha256 and size of a file, off the async threads.
pub(crate) async fn sha256_blocking(path: PathBuf) -> Result<(Digest, u64)> {
    tokio::task::spawn_blocking(move || {
        wtm_store::tree::sha256_file(&path).map_err(FetchError::from)
    })
    .await
    .map_err(|e| FetchError::io("hash task", std::io::Error::other(e.to_string())))?
}

#[cfg(test)]
mod tests;
