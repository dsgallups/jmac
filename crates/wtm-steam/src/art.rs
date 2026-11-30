//! The art cache (ARCHITECTURE §12.2 step 4 "hashed art into `cache/art`", §16.4 `wtm://art`).
//!
//! - **Hashed files.** Each picture is stored once by content: `cache/art/by-hash/<sha256>.<ext>`
//!   (`0644`, written to a temporary name and renamed).
//! - **The layout the app reads** (CCR-3.5-1): `cache/art/<store>-<id>/<kind>.<ext>`
//!   (`steam-588430/capsule.jpg`), a hard link to the hashed file (a copy if the link fails), so
//!   the app's canonicalising reader stays inside `cache/art/` (no symlink). Another extension of
//!   the same kind is removed, so a reader that tries `jpg`, `png`, `webp` in turn finds the new
//!   picture.
//! - **What is accepted.** `https://` only (a loopback `http://` only in tests), at most
//!   [`MAX_ART_BYTES`], and only JPEG, PNG or WebP by their magic bytes (the extension comes from
//!   the bytes, never from the URL or a header). Anything else is refused and nothing is written.
//! - **Refresh.** A kind whose URL did not change since the last fetch is not fetched again
//!   (`cache/art/<store>-<id>/urls.json`); a changed URL (Steam's `?t=` stamp) is.
//!
//! [`ArtFetcher`] is the seam: [`HttpArtFetcher`] in the product (reqwest, bounded), a map of
//! bytes in tests.

use crate::auth::account::{read_json, write_atomic};
use crate::library::store::{ArtKind, StoreItem};
use async_trait::async_trait;
use sha2::Digest as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_model::{CoreError, GameId};

/// The largest picture accepted (the app serves at most this, `art.rs` `MAX_ART_BYTES`).
pub const MAX_ART_BYTES: usize = 16 * 1024 * 1024;

/// How long one picture may take.
pub const FETCH_DEADLINE: Duration = Duration::from_secs(30);

/// Fetches one picture.
#[async_trait]
pub trait ArtFetcher: Send + Sync {
    async fn get(&self, url: &str) -> Result<Vec<u8>, CoreError>;
}

/// The product fetcher: reqwest, `https://` only, bounded in time and size, no cookies.
pub struct HttpArtFetcher {
    client: reqwest::Client,
    allow_loopback_http: bool,
}

impl HttpArtFetcher {
    pub fn new() -> Result<HttpArtFetcher, CoreError> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(FETCH_DEADLINE)
            .user_agent("wintomac")
            // The store CDN redirects between its hosts; only to https, at most 3 times.
            .redirect(reqwest::redirect::Policy::custom(|a| {
                if a.url().scheme() == "https" && a.previous().len() < 3 {
                    a.follow()
                } else {
                    a.stop()
                }
            }))
            .build()
            .map_err(|e| {
                CoreError::internal("cannot build the HTTP client")
                    .with_detail(e.without_url().to_string())
            })?;
        Ok(HttpArtFetcher {
            client,
            allow_loopback_http: false,
        })
    }

    /// Accepts `http://127.0.0.1` (tests against a local server only).
    pub fn allowing_loopback_http(mut self) -> HttpArtFetcher {
        self.allow_loopback_http = true;
        self
    }
}

fn allowed_url(url: &str, loopback_http: bool) -> bool {
    url.starts_with("https://")
        || (loopback_http
            && (url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")))
}

#[async_trait]
impl ArtFetcher for HttpArtFetcher {
    async fn get(&self, url: &str) -> Result<Vec<u8>, CoreError> {
        if !allowed_url(url, self.allow_loopback_http) {
            return Err(CoreError::invalid_input("art is fetched over https only"));
        }
        let net = |e: reqwest::Error| {
            CoreError::network("cannot fetch a game picture")
                .with_detail(e.without_url().to_string())
        };
        let mut resp = self.client.get(url).send().await.map_err(net)?;
        if !resp.status().is_success() {
            return Err(CoreError::network(format!(
                "the store answered HTTP {} for a game picture",
                resp.status().as_u16()
            )));
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(net)? {
            if body.len() + chunk.len() > MAX_ART_BYTES {
                return Err(CoreError::network("a game picture is too large"));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

/// The image type of `bytes`, by magic: `jpg`, `png` or `webp`.
pub fn image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

const EXTS: [&str; 3] = ["jpg", "png", "webp"];

/// The art cache under `$DATA/cache/art`.
#[derive(Debug, Clone)]
pub struct ArtCache {
    root: PathBuf,
}

/// What one refresh did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ArtReport {
    pub fetched: u32,
    pub unchanged: u32,
    pub failed: u32,
}

impl ArtCache {
    /// `root` = `$DATA/cache/art`.
    pub fn new(root: impl Into<PathBuf>) -> ArtCache {
        ArtCache { root: root.into() }
    }

    /// `$DATA/cache/art` of a data root.
    pub fn of_data(data: &Path) -> ArtCache {
        ArtCache::new(data.join("cache").join("art"))
    }

    /// `<store>-<id>` (`steam-588430`): the app's reader's directory name for a game.
    pub fn game_dir(&self, game: &GameId) -> PathBuf {
        self.root.join(game.as_str().replacen(':', "-", 1))
    }

    /// The picture of `kind` for `game`, if cached.
    pub fn file(&self, game: &GameId, kind: ArtKind) -> Option<PathBuf> {
        let dir = self.game_dir(game);
        EXTS.iter()
            .map(|e| dir.join(format!("{}.{e}", kind.as_str())))
            .find(|p| p.is_file())
    }

    fn urls_file(&self, game: &GameId) -> PathBuf {
        self.game_dir(game).join("urls.json")
    }

    /// Stores `bytes` as `game`'s `kind` picture. Blocking.
    pub fn store(&self, game: &GameId, kind: ArtKind, bytes: &[u8]) -> Result<PathBuf, CoreError> {
        let io = |what: &str, p: &Path, e: std::io::Error| {
            CoreError::internal(format!("cannot {what} {}", p.display())).with_detail(e.to_string())
        };
        if bytes.len() > MAX_ART_BYTES {
            return Err(CoreError::invalid_input("a game picture is too large"));
        }
        let ext = image_ext(bytes)
            .ok_or_else(|| CoreError::invalid_input("a game picture is not a JPEG, PNG or WebP"))?;
        let hashed_dir = self.root.join("by-hash");
        std::fs::create_dir_all(&hashed_dir).map_err(|e| io("create", &hashed_dir, e))?;
        let hex = hex::encode(sha2::Sha256::digest(bytes));
        let hashed = hashed_dir.join(format!("{hex}.{ext}"));
        if !hashed.is_file() {
            write_atomic(&hashed, bytes)?;
        }
        let dir = self.game_dir(game);
        std::fs::create_dir_all(&dir).map_err(|e| io("create", &dir, e))?;
        let target = dir.join(format!("{}.{ext}", kind.as_str()));
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = dir.join(format!(
            ".{}.{ext}.tmp-{}-{n}",
            kind.as_str(),
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp);
        if std::fs::hard_link(&hashed, &tmp).is_err() {
            std::fs::copy(&hashed, &tmp).map_err(|e| io("copy", &tmp, e))?;
        }
        std::fs::rename(&tmp, &target).map_err(|e| io("commit", &target, e))?;
        for other in EXTS.iter().filter(|e| **e != ext) {
            let _ = std::fs::remove_file(dir.join(format!("{}.{other}", kind.as_str())));
        }
        Ok(target)
    }

    /// Removes the temporary files a writer that died left in `game`'s folder (a CLI process
    /// exits while its refresh still runs in the background).
    fn sweep_temporaries(&self, game: &GameId) {
        let Ok(rd) = std::fs::read_dir(self.game_dir(game)) else {
            return;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') && name.contains(".tmp-") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    /// Fetches the pictures of `item` that are missing or whose URL changed.
    pub async fn refresh(&self, item: &StoreItem, fetcher: &dyn ArtFetcher) -> ArtReport {
        let game = GameId::steam(item.appid);
        self.sweep_temporaries(&game);
        let mut seen: BTreeMap<ArtKind, String> = read_json(&self.urls_file(&game), "art index")
            .ok()
            .flatten()
            .unwrap_or_default();
        let mut r = ArtReport::default();
        for (kind, url) in &item.art {
            if seen.get(kind) == Some(url) && self.file(&game, *kind).is_some() {
                r.unchanged += 1;
                continue;
            }
            let got = tokio::time::timeout(FETCH_DEADLINE, fetcher.get(url))
                .await
                .unwrap_or_else(|_| Err(CoreError::timeout("a game picture took too long")));
            // Small files, written inline (the caller runs this in a job, off the UI path).
            let stored = got.and_then(|b| self.store(&game, *kind, &b));
            match stored {
                Ok(_) => {
                    seen.insert(*kind, url.clone());
                    r.fetched += 1;
                }
                Err(e) => {
                    tracing::debug!(appid = item.appid, kind = kind.as_str(), error = %e, "art not cached");
                    r.failed += 1;
                }
            }
        }
        if r.fetched > 0
            && let Ok(b) = serde_json::to_vec_pretty(&seen)
        {
            let _ = write_atomic(&self.urls_file(&game), &b);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    const JPEG: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 1, 2, 3];
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    struct Fake(Mutex<HashMap<String, Vec<u8>>>, Mutex<Vec<String>>);

    #[async_trait]
    impl ArtFetcher for Fake {
        async fn get(&self, url: &str) -> Result<Vec<u8>, CoreError> {
            self.1.lock().unwrap().push(url.to_owned());
            self.0
                .lock()
                .unwrap()
                .get(url)
                .cloned()
                .ok_or_else(|| CoreError::network("404"))
        }
    }

    fn item(art: &[(ArtKind, &str)]) -> StoreItem {
        StoreItem {
            appid: 588_430,
            name: None,
            platforms: vec![],
            deck: None,
            art: art.iter().map(|(k, u)| (*k, (*u).to_owned())).collect(),
        }
    }

    #[test]
    fn art_types_come_from_the_bytes() {
        assert_eq!(image_ext(JPEG), Some("jpg"));
        assert_eq!(image_ext(PNG), Some("png"));
        assert_eq!(image_ext(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(image_ext(b"<svg/>"), None);
        assert_eq!(image_ext(b"<html>"), None);
        assert!(allowed_url("https://cdn/x.jpg", false));
        assert!(!allowed_url("http://cdn/x.jpg", false));
        assert!(!allowed_url("http://127.0.0.1:9/x.jpg", false));
        assert!(allowed_url("http://127.0.0.1:9/x.jpg", true));
        assert!(!allowed_url("file:///etc/passwd", true));
    }

    #[tokio::test]
    async fn art_cache_writes_the_app_layout_by_hash_and_refetches_only_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = ArtCache::of_data(tmp.path());
        let f = Fake(
            Mutex::new(HashMap::from([
                ("https://c/cap.jpg?t=1".to_owned(), JPEG.to_vec()),
                ("https://c/hero.jpg".to_owned(), JPEG.to_vec()),
                ("https://c/logo.png".to_owned(), PNG.to_vec()),
                ("https://c/bad".to_owned(), b"<html>not an image".to_vec()),
            ])),
            Mutex::new(Vec::new()),
        );
        let it = item(&[
            (ArtKind::Capsule, "https://c/cap.jpg?t=1"),
            (ArtKind::Hero, "https://c/hero.jpg"),
            (ArtKind::Logo, "https://c/logo.png"),
            (ArtKind::Header, "https://c/bad"),
            (ArtKind::Icon, "https://c/missing"),
        ]);
        let r = cache.refresh(&it, &f).await;
        assert_eq!(
            r,
            ArtReport {
                fetched: 3,
                unchanged: 0,
                failed: 2
            }
        );
        let g = GameId::steam(588_430);
        let dir = tmp.path().join("cache/art/steam-588430");
        assert_eq!(std::fs::read(dir.join("capsule.jpg")).unwrap(), JPEG);
        assert_eq!(std::fs::read(dir.join("logo.png")).unwrap(), PNG);
        assert!(
            !dir.join("header.jpg").exists(),
            "not an image: nothing written"
        );
        assert_eq!(cache.file(&g, ArtKind::Hero), Some(dir.join("hero.jpg")));
        // Same content once in by-hash; the layout files are not symlinks.
        let hashed: Vec<_> = std::fs::read_dir(tmp.path().join("cache/art/by-hash"))
            .unwrap()
            .collect();
        assert_eq!(hashed.len(), 2);
        assert!(
            !std::fs::symlink_metadata(dir.join("capsule.jpg"))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // Unchanged URLs are not fetched again; a new stamp is.
        f.1.lock().unwrap().clear();
        f.0.lock()
            .unwrap()
            .insert("https://c/cap.jpg?t=2".to_owned(), PNG.to_vec());
        let it2 = item(&[
            (ArtKind::Capsule, "https://c/cap.jpg?t=2"),
            (ArtKind::Hero, "https://c/hero.jpg"),
            (ArtKind::Logo, "https://c/logo.png"),
        ]);
        let r = cache.refresh(&it2, &f).await;
        assert_eq!((r.fetched, r.unchanged), (1, 2));
        assert_eq!(*f.1.lock().unwrap(), ["https://c/cap.jpg?t=2"]);
        // Now a PNG: the old JPEG of that kind is gone, so the reader finds the new one.
        assert!(!dir.join("capsule.jpg").exists());
        assert_eq!(std::fs::read(dir.join("capsule.png")).unwrap(), PNG);
        assert!(
            cache
                .store(&g, ArtKind::Icon, &vec![0xff; MAX_ART_BYTES + 1])
                .is_err()
        );
        // A dead writer's temporary goes at the next refresh.
        std::fs::write(dir.join(".hero.jpg.tmp-1-0"), b"x").unwrap();
        cache.refresh(&it2, &f).await;
        assert!(!dir.join(".hero.jpg.tmp-1-0").exists());
    }
}
