//! Game art over the `wtm://art/<game>/<kind>` URI scheme (ARCHITECTURE §16.4 "Art": the async
//! URI scheme resolves only inside `cache/art/`, canonicalised).
//!
//! The UI never sees a path: a tile's `<img src>` is `wtm://art/steam%3A588430/capsule`, and this
//! module answers it with the bytes (the CSP's `img-src` allows `wtm:`). Where the bytes come from
//! is an [`ArtSource`]:
//! - [`ArtSource::Cache`], with the real core: `$DATA/cache/art/<store>-<id>/<kind>.<ext>` (the
//!   interim layout of contract-changes CCR-3.5-1; the art cache itself is WP-3.1's). The file is
//!   canonicalised and must stay inside the canonical `cache/art/` root, so `..`, symlinks and
//!   absolute names cannot reach anything else. Missing art is a `404`: the UI then draws its own
//!   placeholder.
//! - [`ArtSource::Generated`], with `FakeCore` (which touches no disk): a deterministic SVG per
//!   game and kind (a gradient coloured from the game id, the title on the capsule and header), so
//!   the scheme, the CSP and the `<img>` path are exercised end to end in the `ui-slice` suite.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use tauri::http::{Response, StatusCode, Uri, header};
use wintomac_core::CoreApi;
use wintomac_core::model::GameId;

/// The scheme registered in `lib.rs` (and allowed by the CSP's `img-src`).
pub const SCHEME: &str = "wtm";

/// The only host (or first path segment) the scheme serves.
pub const ART_HOST: &str = "art";

/// Largest art file served (Steam's biggest asset, the 2x hero, is ~3 MB).
pub const MAX_ART_BYTES: u64 = 16 * 1024 * 1024;

/// Which picture of a game (Steam's library asset names, research 03 §(e)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtKind {
    /// `library_600x900`: the portrait tile of the library grid.
    Capsule,
    /// `header` (460×215): lists and the game page's fallback.
    Header,
    /// `library_hero` (3840×1240): the game page's banner.
    Hero,
    /// `logo` (transparent): drawn over the hero.
    Logo,
    /// The app icon (square).
    Icon,
}

impl ArtKind {
    pub const ALL: [ArtKind; 5] = [
        ArtKind::Capsule,
        ArtKind::Header,
        ArtKind::Hero,
        ArtKind::Logo,
        ArtKind::Icon,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ArtKind::Capsule => "capsule",
            ArtKind::Header => "header",
            ArtKind::Hero => "hero",
            ArtKind::Logo => "logo",
            ArtKind::Icon => "icon",
        }
    }

    pub fn parse(s: &str) -> Option<ArtKind> {
        ArtKind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The generated picture's size in pixels.
    fn size(self) -> (u32, u32) {
        match self {
            ArtKind::Capsule => (600, 900),
            ArtKind::Header => (460, 215),
            ArtKind::Hero => (1920, 620),
            ArtKind::Logo => (640, 360),
            ArtKind::Icon => (256, 256),
        }
    }
}

/// A parsed art request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtRequest {
    pub game: GameId,
    pub kind: ArtKind,
}

/// Why a request was refused (answered `400`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArtError {
    #[error("not a wtm://art/<game>/<kind> URL")]
    Shape,
    #[error("unknown art kind")]
    Kind,
    #[error("not a game id")]
    Game,
}

/// Parses `wtm://art/<game>/<kind>` (WKWebView hands the URL over as written, host `art`). The
/// form `wtm://localhost/art/<game>/<kind>` is accepted too (Tauri's own URL style). The game id
/// is percent-encoded (`steam%3A588430`); the query (a cache-busting `?v=`) is ignored.
pub fn parse(uri: &Uri) -> Result<ArtRequest, ArtError> {
    let path = uri.path();
    let rest = match uri.host() {
        Some(ART_HOST) => path.strip_prefix('/'),
        Some("localhost") | None => path
            .strip_prefix('/')
            .and_then(|p| p.strip_prefix(ART_HOST))
            .and_then(|p| p.strip_prefix('/')),
        Some(_) => None,
    }
    .ok_or(ArtError::Shape)?;
    let (game, kind) = rest.split_once('/').ok_or(ArtError::Shape)?;
    if kind.contains('/') {
        return Err(ArtError::Shape);
    }
    let kind = ArtKind::parse(kind).ok_or(ArtError::Kind)?;
    let game = percent_decode(game).ok_or(ArtError::Game)?;
    let game = game.parse::<GameId>().map_err(|_| ArtError::Game)?;
    Ok(ArtRequest { game, kind })
}

/// Decodes `%XX` escapes; `None` on a bad escape or a non-UTF-8 result.
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The bytes of one picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Art {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

/// Where art comes from (see the module docs).
#[derive(Debug, Clone)]
pub enum ArtSource {
    Cache(CacheArt),
    Generated,
}

/// The art cache under `$DATA/cache/art/`.
#[derive(Debug, Clone)]
pub struct CacheArt {
    root: PathBuf,
}

/// The extensions looked for, in order, with their media types.
const EXTENSIONS: [(&str, &str); 3] = [
    ("jpg", "image/jpeg"),
    ("png", "image/png"),
    ("webp", "image/webp"),
];

impl CacheArt {
    /// `root` is `$DATA/cache/art` (it may not exist yet).
    pub fn new(root: PathBuf) -> CacheArt {
        CacheArt { root }
    }

    /// The directory of one game: `<store>-<id>` (`steam-588430`, `local-<uuid>`). Game ids are
    /// ASCII letters, digits, `.`, `_` and `-` after the `:` (`GameId`'s validator), so the name
    /// never holds a separator.
    pub fn game_dir(game: &GameId) -> String {
        game.as_str().replacen(':', "-", 1)
    }

    /// The picture, if the cache has one that resolves inside the root. Blocking.
    pub fn find(&self, req: &ArtRequest) -> Option<Art> {
        let root = std::fs::canonicalize(&self.root).ok()?;
        let dir = root.join(CacheArt::game_dir(&req.game));
        for (ext, mime) in EXTENSIONS {
            let candidate = dir.join(format!("{}.{ext}", req.kind.as_str()));
            if let Some(bytes) = read_inside(&root, &candidate) {
                return Some(Art { bytes, mime });
            }
        }
        None
    }
}

/// Reads `path` if it canonicalises to a regular file inside `root` (already canonical) and is at
/// most [`MAX_ART_BYTES`].
fn read_inside(root: &Path, path: &Path) -> Option<Vec<u8>> {
    let real = std::fs::canonicalize(path).ok()?;
    if !real.starts_with(root) || real == root {
        return None;
    }
    let meta = std::fs::metadata(&real).ok()?;
    if !meta.is_file() || meta.len() > MAX_ART_BYTES {
        return None;
    }
    std::fs::read(&real).ok()
}

/// FNV-1a over the game id: the generated picture's colours (stable across runs).
fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Breaks `title` into at most `max_lines` lines of about `width` characters (words kept whole
/// unless a single word is longer).
fn wrap(title: &str, width: usize, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in title.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            last.push('…');
        }
    }
    lines
}

/// A deterministic SVG for `kind` of the game `id` titled `title` (FakeCore's art).
pub fn generated(id: &GameId, title: &str, kind: ArtKind) -> Art {
    let h = fnv(id.as_str());
    let hue1 = h % 360;
    let hue2 = (hue1 + 40 + (h >> 16) % 80) % 360;
    let (w, ht) = kind.size();
    let mut svg = String::new();
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{ht}" viewBox="0 0 {w} {ht}">"#
    );
    if kind != ArtKind::Logo {
        let _ = write!(
            svg,
            concat!(
                r#"<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">"#,
                r#"<stop offset="0" stop-color="hsl({a},58%,46%)"/>"#,
                r#"<stop offset="1" stop-color="hsl({b},62%,20%)"/>"#,
                r#"</linearGradient></defs><rect width="{w}" height="{h}" fill="url(#g)"/>"#
            ),
            a = hue1,
            b = hue2,
            w = w,
            h = ht
        );
    }
    let (width, lines, size) = match kind {
        ArtKind::Capsule => (14, 4, 64),
        ArtKind::Header => (18, 2, 34),
        ArtKind::Logo => (16, 2, 60),
        ArtKind::Icon => (8, 2, 40),
        ArtKind::Hero => (0, 0, 0),
    };
    let text = if lines > 0 {
        wrap(title, width, lines)
    } else {
        Vec::new()
    };
    if !text.is_empty() {
        let line_h = size * 6 / 5;
        let n = u32::try_from(text.len()).unwrap_or(1);
        let top = ht / 2 + size / 3 - (n.saturating_sub(1) * line_h) / 2;
        let _ = write!(
            svg,
            r##"<text x="{x}" text-anchor="middle" font-family="-apple-system, Helvetica, Arial, sans-serif" font-size="{size}" font-weight="700" fill="#fff">"##,
            x = w / 2
        );
        for (i, line) in (0u32..).zip(&text) {
            let _ = write!(
                svg,
                r#"<tspan x="{x}" y="{y}">{t}</tspan>"#,
                x = w / 2,
                y = top + i * line_h,
                t = xml_escape(line)
            );
        }
        svg.push_str("</text>");
    }
    svg.push_str("</svg>");
    Art {
        bytes: svg.into_bytes(),
        mime: "image/svg+xml",
    }
}

fn status(code: StatusCode) -> Response<Vec<u8>> {
    let mut r = Response::new(Vec::new());
    *r.status_mut() = code;
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    r
}

fn ok(art: Art) -> Response<Vec<u8>> {
    let mut r = Response::new(art.bytes);
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(art.mime),
    );
    // A new picture arrives under a new `?v=` (the UI bumps it on `LibraryEvent::ArtReady`).
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("max-age=3600"),
    );
    r
}

/// Answers one request: `200` with the picture, `404` when there is none, `400` for a URL this
/// scheme does not serve, `405` for anything but `GET`.
pub async fn respond(
    core: &dyn CoreApi,
    source: &ArtSource,
    method: &tauri::http::Method,
    uri: &Uri,
) -> Response<Vec<u8>> {
    if method != tauri::http::Method::GET {
        return status(StatusCode::METHOD_NOT_ALLOWED);
    }
    let req = match parse(uri) {
        Ok(r) => r,
        Err(e) => {
            log::debug!("art: refused {uri}: {e}");
            return status(StatusCode::BAD_REQUEST);
        }
    };
    let found = match source {
        ArtSource::Cache(cache) => {
            let cache = cache.clone();
            let r = req.clone();
            tauri::async_runtime::spawn_blocking(move || cache.find(&r))
                .await
                .ok()
                .flatten()
        }
        ArtSource::Generated => core
            .game_get(req.game.clone())
            .await
            .ok()
            .map(|d| generated(&req.game, &d.summary.title, req.kind)),
    };
    match found {
        Some(art) => ok(art),
        None => status(StatusCode::NOT_FOUND),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use wintomac_core::FakeCore;

    fn uri(s: &str) -> Uri {
        s.parse().expect("test uri")
    }

    /// A scratch directory under the system temp dir, removed on drop (no extra crate).
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Scratch {
            static N: AtomicU32 = AtomicU32::new(0);
            let p = std::env::temp_dir().join(format!(
                "wtm-art-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&p).expect("scratch dir");
            Scratch(p)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn art_parse_accepts_the_scheme_forms_and_ignores_the_query() {
        let r = parse(&uri("wtm://art/steam%3A588430/capsule?v=3")).expect("parse");
        assert_eq!(r.game, GameId::steam(588_430));
        assert_eq!(r.kind, ArtKind::Capsule);
        let r = parse(&uri("wtm://localhost/art/steam%3a967460/hero")).expect("localhost form");
        assert_eq!(r.game, GameId::steam(967_460));
        assert_eq!(r.kind, ArtKind::Hero);
        let local = "local:00000000-0000-4000-8000-000000000001";
        let r = parse(&uri(&format!(
            "wtm://art/{}/icon",
            local.replace(':', "%3A")
        )))
        .expect("local id");
        assert_eq!(r.game.as_str(), local);
        for k in ArtKind::ALL {
            assert_eq!(ArtKind::parse(k.as_str()), Some(k));
        }
    }

    #[test]
    fn art_parse_refuses_everything_else() {
        for (u, e) in [
            ("wtm://art/steam%3A1/poster", ArtError::Kind),
            ("wtm://art/steam%3A1", ArtError::Shape),
            ("wtm://art/steam%3A1/capsule/extra", ArtError::Shape),
            ("wtm://other/steam%3A1/capsule", ArtError::Shape),
            ("wtm://art/..%2F..%2Fetc/capsule", ArtError::Game),
            ("wtm://art/steam%3A1%2F..%2F..%2Fx/capsule", ArtError::Game),
            ("wtm://art/steam%3Aabc/capsule", ArtError::Game),
            ("wtm://art/steam%3A1%ZZ/capsule", ArtError::Game),
            ("wtm://art/%2Fetc%2Fpasswd/capsule", ArtError::Game),
        ] {
            assert_eq!(parse(&uri(u)), Err(e), "{u}");
        }
    }

    #[test]
    fn art_cache_serves_files_inside_the_root_only() {
        let s = Scratch::new();
        let root = s.0.join("cache").join("art");
        let game_dir = root.join("steam-588430");
        std::fs::create_dir_all(&game_dir).unwrap();
        std::fs::write(game_dir.join("capsule.jpg"), b"\xff\xd8jpeg").unwrap();
        std::fs::write(game_dir.join("hero.png"), b"\x89PNG").unwrap();
        // A file outside the root and a symlink to it inside the root.
        std::fs::write(s.0.join("secret.jpg"), b"secret").unwrap();
        std::os::unix::fs::symlink(s.0.join("secret.jpg"), game_dir.join("logo.jpg")).unwrap();
        // An oversized file.
        let big = std::fs::File::create(game_dir.join("icon.png")).unwrap();
        big.set_len(MAX_ART_BYTES + 1).unwrap();
        let cache = CacheArt::new(root.clone());
        let req = |kind| ArtRequest {
            game: GameId::steam(588_430),
            kind,
        };
        assert_eq!(
            cache.find(&req(ArtKind::Capsule)),
            Some(Art {
                bytes: b"\xff\xd8jpeg".to_vec(),
                mime: "image/jpeg"
            })
        );
        assert_eq!(cache.find(&req(ArtKind::Hero)).unwrap().mime, "image/png");
        assert_eq!(
            cache.find(&req(ArtKind::Logo)),
            None,
            "symlink out of the root"
        );
        assert_eq!(cache.find(&req(ArtKind::Icon)), None, "over the size cap");
        assert_eq!(cache.find(&req(ArtKind::Header)), None, "missing");
        // A root that does not exist yet answers nothing.
        assert_eq!(
            CacheArt::new(s.0.join("nope")).find(&req(ArtKind::Capsule)),
            None
        );
        assert_eq!(
            CacheArt::game_dir(&"local:0a-1".parse::<GameId>().unwrap()),
            "local-0a-1"
        );
    }

    #[test]
    fn art_generated_is_deterministic_escaped_svg() {
        let id = GameId::steam(356_670);
        let a = generated(&id, "Spooky's <Jump> & Scare Mansion", ArtKind::Capsule);
        assert_eq!(a.mime, "image/svg+xml");
        assert_eq!(
            a,
            generated(&id, "Spooky's <Jump> & Scare Mansion", ArtKind::Capsule)
        );
        let svg = String::from_utf8(a.bytes).unwrap();
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\""));
        assert!(svg.contains(">Spooky&apos;s<"), "{svg}");
        assert!(svg.contains(">&lt;Jump&gt; &amp; Scare<"), "{svg}");
        assert!(!svg.contains("<Jump>"));
        assert!(!svg.contains("style="), "no inline styles (CSP)");
        let other =
            String::from_utf8(generated(&GameId::steam(1), "x", ArtKind::Capsule).bytes).unwrap();
        assert_ne!(svg, other, "colours come from the id");
        let hero = String::from_utf8(generated(&id, "Title", ArtKind::Hero).bytes).unwrap();
        assert!(!hero.contains("<text"), "the hero carries no title");
        let logo = String::from_utf8(generated(&id, "Title", ArtKind::Logo).bytes).unwrap();
        assert!(!logo.contains("<rect"), "the logo is transparent");
        assert_eq!(
            wrap("a b c d e f g h i j k l m n o p q r s t", 3, 2),
            vec!["a b".to_owned(), "c d…".to_owned()]
        );
    }

    #[tokio::test]
    async fn art_respond_serves_fake_core_art_and_refuses_bad_requests() {
        let core: Arc<dyn CoreApi> = Arc::new(FakeCore::new());
        let get = tauri::http::Method::GET;
        let r = respond(
            core.as_ref(),
            &ArtSource::Generated,
            &get,
            &uri("wtm://art/steam%3A588430/capsule"),
        )
        .await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers()[header::CONTENT_TYPE], "image/svg+xml");
        let body = String::from_utf8_lossy(r.body()).into_owned();
        assert!(
            body.contains(">Fallout<") && body.contains(">Shelter<"),
            "{body}"
        );
        let missing = respond(
            core.as_ref(),
            &ArtSource::Generated,
            &get,
            &uri("wtm://art/steam%3A1/capsule"),
        )
        .await;
        assert_eq!(
            missing.status(),
            StatusCode::NOT_FOUND,
            "not in the library"
        );
        let bad = respond(
            core.as_ref(),
            &ArtSource::Generated,
            &get,
            &uri("wtm://art/nope/capsule"),
        )
        .await;
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        let post = respond(
            core.as_ref(),
            &ArtSource::Generated,
            &tauri::http::Method::POST,
            &uri("wtm://art/steam%3A588430/capsule"),
        )
        .await;
        assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);
        // The cache source answers 404 for a game with no file.
        let s = Scratch::new();
        let cache = ArtSource::Cache(CacheArt::new(s.0.clone()));
        let none = respond(
            core.as_ref(),
            &cache,
            &get,
            &uri("wtm://art/steam%3A588430/capsule"),
        )
        .await;
        assert_eq!(none.status(), StatusCode::NOT_FOUND);
    }
}
