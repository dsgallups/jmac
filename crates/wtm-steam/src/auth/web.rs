//! The Steam Web API transport (`api.steampowered.com`): keyless form POSTs for
//! `IAuthenticationService`, GETs with an access token for `IPlayerService` (spike 03 Q3).
//!
//! [`WebApi`] is the seam: [`ReqwestApi`] is the product transport; tests script Steam's answers
//! with an in-process transport, or run `ReqwestApi` against an `httpmock` server. A request's
//! secret fields (`refresh_token`, `access_token`, `request_id`) are `Secret<String>`, so neither
//! `Debug` nor an error message can show them; transport errors drop the URL (a GET carries the
//! access token in its query, as the Web API requires).

use async_trait::async_trait;
use std::fmt;
use std::time::Duration;
use wtm_model::{CoreError, Secret};

/// The production Web API root.
pub const STEAM_API: &str = "https://api.steampowered.com/";

/// Responses larger than this are refused (an owned-games list of 10,000 titles is ~1.5 MB).
pub const MAX_BODY: usize = 16 << 20;

/// HTTP method of a Web API call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// One form or query field.
#[derive(Clone)]
pub enum Field {
    Plain(String),
    Secret(Secret<String>),
}

impl Field {
    pub(crate) fn value(&self) -> &str {
        match self {
            Field::Plain(s) => s,
            Field::Secret(s) => s.expose(),
        }
    }
}

impl fmt::Debug for Field {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Field::Plain(s) => write!(f, "{s:?}"),
            Field::Secret(_) => f.write_str(wtm_model::REDACTED),
        }
    }
}

impl From<&str> for Field {
    fn from(s: &str) -> Field {
        Field::Plain(s.to_owned())
    }
}

impl From<String> for Field {
    fn from(s: String) -> Field {
        Field::Plain(s)
    }
}

impl From<Secret<String>> for Field {
    fn from(s: Secret<String>) -> Field {
        Field::Secret(s)
    }
}

/// A Web API call: `path` is relative to the API root (`IAuthenticationService/…/v1/`).
#[derive(Debug, Clone)]
pub struct WebRequest {
    pub method: Method,
    pub path: String,
    pub fields: Vec<(&'static str, Field)>,
}

impl WebRequest {
    pub fn post(path: impl Into<String>) -> WebRequest {
        WebRequest {
            method: Method::Post,
            path: path.into(),
            fields: Vec::new(),
        }
    }

    pub fn get(path: impl Into<String>) -> WebRequest {
        WebRequest {
            method: Method::Get,
            path: path.into(),
            fields: Vec::new(),
        }
    }

    pub fn field(mut self, name: &'static str, value: impl Into<Field>) -> WebRequest {
        self.fields.push((name, value.into()));
        self
    }

    /// The value of a field (tests and fakes).
    pub fn get_field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.value())
    }

    /// `application/x-www-form-urlencoded` of the fields.
    pub fn encoded(&self) -> String {
        let mut out = String::new();
        for (i, (k, v)) in self.fields.iter().enumerate() {
            if i > 0 {
                out.push('&');
            }
            encode_into(&mut out, k);
            out.push('=');
            encode_into(&mut out, v.value());
        }
        out
    }
}

/// Percent-encodes everything but RFC 3986 unreserved characters (space as `%20`, which every
/// form decoder accepts).
fn encode_into(out: &mut String, s: &str) {
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[usize::from(b >> 4)] as char);
                out.push(HEX[usize::from(b & 15)] as char);
            }
        }
    }
}

/// What came back.
#[derive(Clone, PartialEq, Eq)]
pub struct WebResponse {
    pub status: u16,
    pub content_type: Option<String>,
    /// Steam's `x-eresult` header (`1` = OK).
    pub eresult: Option<i32>,
    pub body: Vec<u8>,
}

impl fmt::Debug for WebResponse {
    // The body may carry tokens (a poll that approved), so it is never printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebResponse")
            .field("status", &self.status)
            .field("content_type", &self.content_type)
            .field("eresult", &self.eresult)
            .field("body_len", &self.body.len())
            .finish()
    }
}

impl WebResponse {
    /// A `200 application/json` answer with `x-eresult: 1` (fakes and tests).
    pub fn json(body: serde_json::Value) -> WebResponse {
        WebResponse {
            status: 200,
            content_type: Some("application/json; charset=utf-8".into()),
            eresult: Some(1),
            body: body.to_string().into_bytes(),
        }
    }
}

/// The transport seam.
#[async_trait]
pub trait WebApi: Send + Sync {
    async fn call(&self, request: WebRequest) -> Result<WebResponse, CoreError>;
}

/// The product transport: reqwest with rustls and the platform verifier.
pub struct ReqwestApi {
    client: reqwest::Client,
    base: String,
}

impl ReqwestApi {
    /// The transport for `base` (must end in `/`); [`STEAM_API`] in the product.
    pub fn new(base: &str) -> Result<ReqwestApi, CoreError> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("wintomac/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| {
                CoreError::internal("cannot build the HTTP client")
                    .with_detail(e.without_url().to_string())
            })?;
        let mut base = base.to_owned();
        if !base.ends_with('/') {
            base.push('/');
        }
        Ok(ReqwestApi { client, base })
    }

    pub fn steam() -> Result<ReqwestApi, CoreError> {
        ReqwestApi::new(STEAM_API)
    }
}

#[async_trait]
impl WebApi for ReqwestApi {
    async fn call(&self, r: WebRequest) -> Result<WebResponse, CoreError> {
        let url = format!("{}{}", self.base, r.path.trim_start_matches('/'));
        let req = match r.method {
            Method::Get if r.fields.is_empty() => self.client.get(url),
            Method::Get => self.client.get(format!("{url}?{}", r.encoded())),
            Method::Post => self
                .client
                .post(url)
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(r.encoded()),
        };
        let net = |e: reqwest::Error| {
            let timeout = e.is_timeout();
            let e = e.without_url();
            let msg = format!("cannot reach Steam ({})", r.path);
            if timeout {
                CoreError::timeout(msg).with_detail(e.to_string())
            } else {
                CoreError::network(msg).with_detail(e.to_string())
            }
        };
        let mut resp = req.send().await.map_err(net)?;
        let status = resp.status().as_u16();
        let header = |n: &str| {
            resp.headers()
                .get(n)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let content_type = header("content-type");
        let eresult = header("x-eresult").and_then(|v| v.trim().parse().ok());
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(net)? {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(CoreError::network(format!(
                    "Steam's answer to {} is larger than {} MB",
                    r.path,
                    MAX_BODY >> 20
                )));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(WebResponse {
            status,
            content_type,
            eresult,
            body,
        })
    }
}

/// Steam EResult codes the auth and library calls interpret.
pub mod eresult {
    pub const OK: i32 = 1;
    pub const FAIL: i32 = 2;
    pub const INVALID_PASSWORD: i32 = 5;
    pub const INVALID_PARAM: i32 = 8;
    pub const FILE_NOT_FOUND: i32 = 9;
    pub const ACCESS_DENIED: i32 = 15;
    pub const TIMEOUT: i32 = 16;
    pub const SERVICE_UNAVAILABLE: i32 = 20;
    pub const EXPIRED: i32 = 27;
    pub const RATE_LIMIT_EXCEEDED: i32 = 84;

    /// Worth trying again later (not the user's doing).
    pub fn is_transient(e: i32) -> bool {
        matches!(
            e,
            FAIL | TIMEOUT | SERVICE_UNAVAILABLE | RATE_LIMIT_EXCEEDED
        )
    }
}

/// A Web API answer after the HTTP-level checks.
#[derive(Debug)]
pub enum Answer {
    /// `x-eresult: 1` (or absent) and a JSON body: its `response` object.
    Ok(serde_json::Map<String, serde_json::Value>),
    /// `x-eresult` other than 1 (the body is empty or meaningless then).
    EResult(i32),
}

/// The message for a token the CM refused: one QR scan fixes it (§12.1 "a re-scan happens only
/// after revocation or expiry"). Only the CM may say this: the Web API refused live tokens with
/// eresult 63 and dead ones with eresult 15, so its answers are no verdict on a sign-in
/// [M M2 sitting 2026-11-04].
pub const RESCAN: &str = "Steam no longer accepts this sign-in; scan the QR code again";

/// Classifies a response. Errors arrive as HTML or JSON [M S03 Q3]: `401`/`403` (an HTML
/// "Unauthorized" page for a bad or missing token) is `Unsupported`, no verdict on the sign-in
/// ([`RESCAN`]); `429` and `5xx` are transient network errors; a `2xx` that is not JSON is an
/// internal error. The body never reaches a message (it may echo a parameter).
pub fn classify(resp: &WebResponse, what: &str) -> Result<Answer, CoreError> {
    let ct = resp.content_type.as_deref().unwrap_or("");
    let detail = format!(
        "{what}: HTTP {} ({})",
        resp.status,
        if ct.is_empty() { "no content type" } else { ct }
    );
    match resp.status {
        200..=299 => {}
        401 | 403 => {
            return Err(
                CoreError::unsupported(format!("Steam's Web API refused {what}"))
                    .with_detail(detail),
            );
        }
        429 => {
            return Err(
                CoreError::network("Steam is limiting requests; try again in a minute")
                    .with_detail(detail),
            );
        }
        500..=599 => {
            return Err(
                CoreError::network("Steam's Web API is unavailable right now").with_detail(detail),
            );
        }
        _ => return Err(CoreError::network(format!("Steam refused {what}")).with_detail(detail)),
    }
    if let Some(e) = resp.eresult.filter(|&e| e != eresult::OK) {
        return Ok(Answer::EResult(e));
    }
    let looks_html =
        ct.contains("html") || resp.body.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<');
    if looks_html {
        return Err(
            CoreError::internal(format!("Steam answered {what} with a web page"))
                .with_detail(detail),
        );
    }
    let v: serde_json::Value = serde_json::from_slice(&resp.body).map_err(|e| {
        CoreError::internal(format!("Steam's answer to {what} is not JSON"))
            .with_detail(format!("{detail}: {e}"))
    })?;
    match v {
        serde_json::Value::Object(mut o) => match o.remove("response") {
            Some(serde_json::Value::Object(r)) => Ok(Answer::Ok(r)),
            // GetOwnedGames answers `{"response":{}}` for a private profile; a missing
            // `response` is malformed.
            _ => Err(CoreError::internal(format!(
                "Steam's answer to {what} has no response object"
            ))
            .with_detail(detail)),
        },
        _ => Err(
            CoreError::internal(format!("Steam's answer to {what} is not an object"))
                .with_detail(detail),
        ),
    }
}

/// A string field (Steam writes u64s as strings, small numbers as numbers).
pub(crate) fn str_field(o: &serde_json::Map<String, serde_json::Value>, k: &str) -> Option<String> {
    match o.get(k)? {
        serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// A non-negative integer field, from a number or a decimal string.
pub(crate) fn u64_field(o: &serde_json::Map<String, serde_json::Value>, k: &str) -> Option<u64> {
    match o.get(k)? {
        serde_json::Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}
