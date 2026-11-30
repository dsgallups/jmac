//! ProtonDB and anti-cheat hints (ARCHITECTURE §14; M4 contracts D2, D4, D11): read from the
//! side-cars in `$DATA/compat/` and, for ProtonDB, refreshed from the live summaries endpoint on a
//! game's detail page.
//!
//! - **Side-cars.** `compat/protondb-<yyyymm>.json` (ODbL) and `compat/anticheat-<yyyymm>.json`
//!   (MIT), the newest snapshot of each; built by `cargo xtask protondb` (shipping them with the
//!   app is a later contract change, kickoff R10). Parsed once per file version and kept in
//!   memory.
//! - **Live** (`protondb_hint` only, and only while `Settings.protondb_online` is on, D11: the
//!   caller passes no fetcher otherwise, and then only the side-car answers). Called only from
//!   Rust (the endpoint's CORS admits only protondb.com), at most one request per second across
//!   the process, with a descriptive User-Agent. Each answer is cached in
//!   `compat/protondb-live/<appid>.json` with its ETag: used without asking for 7 days, then
//!   revalidated with `If-None-Match` (a `304` renews it). A `404` is cached like an answer (no
//!   summary: the side-car speaks). Without the network, or on a malformed answer (one without
//!   `tier` reads as "the API changed"), a stale entry still answers, then the side-car. ProtonDB's
//!   `pending` (too few reports) is a hint only when the side-car knows nothing better.
//! - **The base URL** is a seam private to this service ([`HttpFetch::new`]); tests point it at a
//!   local server. No test and no agent ever reaches protondb.com (kickoff rule 7).
//! - **Index.** Each answer refreshes the app's `compat_hints` row (`0070_protondb.sql`) when the
//!   data root's `state.sqlite` exists, so the library can list and filter without the files.
//! - **Never configuration.** A hint is a label ("Linux/Proton hint"); nothing here changes a
//!   launch.

use async_trait::async_trait;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use wtm_compat::anticheat::{self, Support};
use wtm_compat::protondb::{self, LiveEntry, Pacer, Sidecar, Summary, Tier};
use wtm_model::{CoreError, Rating};

use crate::api::{AnticheatHintDto, AnticheatSupport, HintSource, ProtonDbHint};
use wtm_model::IssueFlag;

/// `snapshot` of a hint that came from the live endpoint (a side-car's is its `yyyymm`).
pub(crate) const LIVE_SNAPSHOT: &str = "live";
/// One live request.
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// What a live request answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fetched {
    Fresh { etag: Option<String>, body: String },
    NotModified,
    NotFound,
}

/// The live summaries endpoint (a seam inside this service, so tests answer from a local server).
#[async_trait]
pub(crate) trait SummaryFetch: Send + Sync {
    async fn get(&self, appid: u32, etag: Option<&str>) -> Result<Fetched, CoreError>;
}

/// The product fetcher: reqwest (rustls), paced to one request per second process-wide.
pub(crate) struct HttpFetch {
    client: reqwest::Client,
    base: String,
}

impl HttpFetch {
    pub(crate) fn new(base: &str) -> Result<HttpFetch, CoreError> {
        let client = reqwest::Client::builder()
            .user_agent(concat!(
                "wintomac/",
                env!("CARGO_PKG_VERSION"),
                " (ProtonDB hints for a game's page; at most 1 request/s, 7-day cache)"
            ))
            .timeout(FETCH_TIMEOUT)
            .redirect(reqwest::redirect::Policy::limited(3))
            .build()
            .map_err(|e| CoreError::internal(format!("http client: {e}")))?;
        Ok(HttpFetch {
            client,
            base: base.to_owned(),
        })
    }
}

/// The process-wide pacer (§14: ≤ 1 req/s).
fn pacer() -> &'static tokio::sync::Mutex<Pacer> {
    static P: OnceLock<tokio::sync::Mutex<Pacer>> = OnceLock::new();
    P.get_or_init(|| tokio::sync::Mutex::new(Pacer::new()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub(crate) fn now_secs() -> u64 {
    now_ms() / 1000
}

#[async_trait]
impl SummaryFetch for HttpFetch {
    async fn get(&self, appid: u32, etag: Option<&str>) -> Result<Fetched, CoreError> {
        let wait = pacer().lock().await.reserve(now_ms());
        if wait > 0 {
            tokio::time::sleep(Duration::from_millis(wait)).await;
        }
        let mut req = self.client.get(protondb::summary_url(&self.base, appid));
        if let Some(e) = etag {
            req = req.header(reqwest::header::IF_NONE_MATCH, e);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| CoreError::network(format!("ProtonDB: {e}")))?;
        match resp.status().as_u16() {
            304 => Ok(Fetched::NotModified),
            404 => Ok(Fetched::NotFound),
            200 => {
                let etag = resp
                    .headers()
                    .get(reqwest::header::ETAG)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                let body = resp
                    .text()
                    .await
                    .map_err(|e| CoreError::network(format!("ProtonDB: {e}")))?;
                Ok(Fetched::Fresh { etag, body })
            }
            other => Err(CoreError::network(format!(
                "ProtonDB answered HTTP {other}"
            ))),
        }
    }
}

/// The product fetcher, made once.
pub(crate) fn http() -> Result<Arc<dyn SummaryFetch>, CoreError> {
    static F: OnceLock<Arc<dyn SummaryFetch>> = OnceLock::new();
    if let Some(f) = F.get() {
        return Ok(f.clone());
    }
    let f: Arc<dyn SummaryFetch> = Arc::new(HttpFetch::new(protondb::SUMMARY_BASE)?);
    Ok(F.get_or_init(|| f).clone())
}

/// The ProtonDB tier as the shared rating scale.
pub(crate) fn rating(t: Tier) -> Rating {
    match t {
        Tier::Platinum => Rating::Platinum,
        Tier::Gold => Rating::Gold,
        Tier::Silver => Rating::Silver,
        Tier::Bronze => Rating::Bronze,
        Tier::Borked => Rating::Borked,
    }
}

/// The newest `<prefix><yyyymm>.json` in `dir`.
fn newest(dir: &Path, snapshot_of: fn(&str) -> Option<&str>) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir).ok()?;
    rd.filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            snapshot_of(&name).map(|s| (s.to_owned(), e.path()))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, p)| p)
}

/// A parsed side-car, cached by path and modification time.
struct Cached<T> {
    path: PathBuf,
    modified: Option<SystemTime>,
    value: Arc<T>,
}

fn load<T>(
    cache: &Mutex<Option<Cached<T>>>,
    path: &Path,
    parse: fn(&str) -> Result<T, String>,
) -> Result<Arc<T>, CoreError> {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let mut c = cache.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(hit) = c.as_ref()
        && hit.path == path
        && hit.modified == modified
    {
        return Ok(hit.value.clone());
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| CoreError::integrity(format!("Cannot read {}: {e}", path.display())))?;
    let value = Arc::new(
        parse(&text)
            .map_err(|e| CoreError::integrity(format!("{} is damaged: {e}", path.display())))?,
    );
    *c = Some(Cached {
        path: path.to_owned(),
        modified,
        value: value.clone(),
    });
    Ok(value)
}

/// The compat side-cars' directory, `$DATA/compat` (`Paths::compat`, M4 contracts B4).
fn compat_dir(data: &Path) -> PathBuf {
    wtm_store::Paths::custom(data).compat()
}

/// The newest ProtonDB side-car under `data/compat`, if any.
pub(crate) fn protondb_sidecar(data: &Path) -> Result<Option<Arc<Sidecar>>, CoreError> {
    static C: Mutex<Option<Cached<Sidecar>>> = Mutex::new(None);
    let Some(path) = newest(&compat_dir(data), protondb::snapshot_of_file) else {
        return Ok(None);
    };
    load(&C, &path, |t| Sidecar::parse(t).map_err(|e| e.0)).map(Some)
}

/// The newest anti-cheat side-car under `data/compat`, if any.
pub(crate) fn anticheat_sidecar(data: &Path) -> Result<Option<Arc<anticheat::Sidecar>>, CoreError> {
    static C: Mutex<Option<Cached<anticheat::Sidecar>>> = Mutex::new(None);
    let Some(path) = newest(&compat_dir(data), anticheat::snapshot_of_file) else {
        return Ok(None);
    };
    load(&C, &path, |t| anticheat::Sidecar::parse(t).map_err(|e| e.0)).map(Some)
}

fn from_sidecar(data: &Path, appid: u32) -> Result<Option<ProtonDbHint>, CoreError> {
    Ok(protondb_sidecar(data)?.and_then(|s| {
        s.get(appid).map(|a| ProtonDbHint {
            appid,
            tier: rating(a.tier),
            reports: a.reports,
            snapshot: s.snapshot.clone(),
            source: Some(HintSource::Sidecar),
            confidence: None,
            best_tier: None,
            trending_tier: None,
            oob_rate_milli: a.oob,
            fetched_at: None,
            pending: false,
        })
    }))
}

/// A live answer as a hint: its tier, or ProtonDB's `pending` (no tier yet). `None` for a tier
/// spelled in a way this build does not know.
fn from_live(appid: u32, s: &Summary, checked_at: u64) -> Option<ProtonDbHint> {
    let pending = s.tier.as_deref() == Some("pending");
    let tier = s.tier().map(rating);
    if tier.is_none() && !pending {
        return None;
    }
    let parse = |t: &Option<String>| t.as_deref().and_then(Tier::parse).map(rating);
    Some(ProtonDbHint {
        appid,
        tier: tier.unwrap_or(Rating::Untested),
        reports: s.reports(),
        snapshot: LIVE_SNAPSHOT.to_owned(),
        source: Some(HintSource::Live),
        confidence: s.confidence.clone().filter(|c| !c.is_empty()),
        best_tier: parse(&s.best_reported_tier),
        trending_tier: parse(&s.trending_tier),
        oob_rate_milli: None,
        fetched_at: Some(crate::crash::utc_stamp(
            checked_at.saturating_mul(1000),
            true,
        )),
        pending,
    })
}

fn live_path(data: &Path, appid: u32) -> PathBuf {
    compat_dir(data)
        .join("protondb-live")
        .join(format!("{appid}.json"))
}

fn read_live(data: &Path, appid: u32) -> Option<LiveEntry> {
    let text = std::fs::read_to_string(live_path(data, appid)).ok()?;
    LiveEntry::parse(&text).filter(|e| e.appid == appid)
}

/// Writes the cache entry (a unique temp file + rename; a cache may be lost, so a failure is
/// only logged).
fn write_live(data: &Path, e: &LiveEntry) {
    let path = live_path(data, e.appid);
    if let Err(err) = super::write_atomic(&path, &e.to_text()) {
        tracing::debug!(appid = e.appid, "protondb live cache not written: {err}");
    }
}

/// Runs blocking file work off the runtime.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::internal(format!("compat task: {e}")))?
}

/// The ProtonDB hint for `appid` (see the module doc for the order of sources). `fetch` is the
/// live endpoint, `None` while `Settings.protondb_online` is off: then only the side-car answers.
pub(crate) async fn protondb_hint(
    data: &Path,
    appid: u32,
    fetch: Option<&dyn SummaryFetch>,
    now: u64,
) -> Result<Option<ProtonDbHint>, CoreError> {
    if appid == 0 {
        return Err(CoreError::invalid_input("A Steam appid is never 0."));
    }
    let side = {
        let d = data.to_owned();
        move || from_sidecar(&d, appid)
    };
    let Some(fetch) = fetch else {
        return blocking(side).await;
    };
    let cached = {
        let d = data.to_owned();
        blocking(move || Ok(read_live(&d, appid))).await?
    };
    let live = if let Some(e) = cached.as_ref().filter(|e| e.is_fresh(now)) {
        Some(e.clone())
    } else {
        let etag = cached.as_ref().and_then(|e| e.etag.clone());
        let answer = fetch.get(appid, etag.as_deref()).await;
        let entry = match answer {
            Ok(Fetched::Fresh { etag, body }) => match Summary::parse(&body) {
                Ok(summary) => Some(LiveEntry {
                    schema: protondb::LIVE_SCHEMA,
                    appid,
                    etag,
                    checked_at: now,
                    summary: Some(summary),
                }),
                Err(e) => {
                    tracing::warn!(appid, error = %e, "ProtonDB answered something else");
                    None
                }
            },
            Ok(Fetched::NotModified) => cached.clone().map(|mut e| {
                e.checked_at = now;
                e
            }),
            Ok(Fetched::NotFound) => Some(LiveEntry {
                schema: protondb::LIVE_SCHEMA,
                appid,
                etag: None,
                checked_at: now,
                summary: None,
            }),
            Err(e) => {
                tracing::debug!(appid, error = %e, "ProtonDB is out of reach");
                None
            }
        };
        if let Some(e) = entry.clone() {
            let d = data.to_owned();
            blocking(move || {
                write_live(&d, &e);
                Ok(())
            })
            .await?;
        }
        // A new answer, else the stale one.
        entry.or(cached)
    };
    let live = live.and_then(|e| {
        let checked = e.checked_at;
        e.summary.and_then(|s| from_live(appid, &s, checked))
    });
    match live {
        Some(h) if !h.pending => Ok(Some(h)),
        // `pending` only when the side-car has nothing.
        pending => Ok(blocking(side).await?.or(pending)),
    }
}

/// The verdict of AWACY's label.
pub(crate) fn support(s: Support) -> AnticheatSupport {
    match s {
        Support::NotSupported => AnticheatSupport::NotSupported,
        Support::WineProton => AnticheatSupport::WineProton,
        Support::Unknown => AnticheatSupport::Unknown,
    }
}

/// The UI's label: capitalised as a sentence ("Kernel anti-cheat: not supported").
fn label(s: Support) -> String {
    let l = s.label();
    let mut c = l.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The anti-cheat hint for `appid` (M4 contracts D4): the side-car's entry, or `unknown` when the
/// side-car lists none; `None` without a side-car.
pub(crate) fn anticheat_hint(
    data: &Path,
    appid: u32,
) -> Result<Option<AnticheatHintDto>, CoreError> {
    let Some(s) = anticheat_sidecar(data)? else {
        return Ok(None);
    };
    let (sup, anticheats, flags) = match s.get(appid) {
        Some(a) => (a.support, a.anticheats.clone(), a.flags()),
        None => (Support::Unknown, vec![], vec![]),
    };
    Ok(Some(AnticheatHintDto {
        appid,
        support: support(sup),
        label: label(sup),
        anticheats,
        flags: flags
            .into_iter()
            .filter_map(|f| IssueFlag::new(f).ok())
            .collect(),
        snapshot: s.snapshot.clone(),
    }))
}

/// The library tile's verdict (`GameSummary.anticheat_support`, D2): only a title the side-car
/// lists; a damaged side-car reads as no data (and is logged).
pub(crate) fn anticheat_support(data: &Path, appid: u32) -> Option<AnticheatSupport> {
    match anticheat_sidecar(data) {
        Ok(s) => s.and_then(|s| s.get(appid).map(|a| support(a.support))),
        Err(e) => {
            tracing::warn!(error = %e, "the anti-cheat side-car is unreadable");
            None
        }
    }
}

/// Refreshes `appid`'s `compat_hints` row from what was just answered (best effort: the table
/// is only an index; nothing is written on a data root without `state.sqlite`).
pub(crate) fn index(
    data: &Path,
    appid: u32,
    protondb: Option<&ProtonDbHint>,
    anticheat: Option<&AnticheatHintDto>,
    now: u64,
) {
    let paths = wtm_store::Paths::custom(data);
    if !paths.state_db().is_file() {
        return;
    }
    let r = (|| -> Result<(), wtm_store::StoreError> {
        let db = wtm_store::StateDb::open(&paths.state_db())?;
        let old = db.compat_hint_get(appid)?;
        let mut row = old.unwrap_or(wtm_store::compat_rows::CompatHintRow {
            appid,
            protondb_tier: None,
            protondb_reports: 0,
            protondb_snapshot: None,
            anticheat: None,
            anticheat_snapshot: None,
            updated_at: 0,
        });
        if let Some(p) = protondb {
            row.protondb_tier = (!p.pending).then_some(p.tier);
            row.protondb_reports = p.reports;
            row.protondb_snapshot = Some(p.snapshot.clone());
        }
        if let Some(a) = anticheat {
            row.anticheat = Some(a.support.key().to_owned());
            row.anticheat_snapshot = Some(a.snapshot.clone());
        }
        row.updated_at = i64::try_from(now).unwrap_or(i64::MAX);
        db.compat_hint_put(&row)
    })();
    if let Err(e) = r {
        tracing::warn!(appid, error = %e, "the compat_hints index was not updated");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn data() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    /// A side-car with one app, written like `cargo xtask protondb` does.
    fn write_sidecar(dir: &Path, snapshot: &str, appid: u32, verdicts: &[&str]) {
        let mut b = protondb::Builder::new();
        let reports: Vec<String> = verdicts
            .iter()
            .map(|v| {
                format!(
                    r#"{{"app":{{"steam":{{"appId":"{appid}"}}}},"timestamp":1,"responses":{{"verdict":"{v}"}}}}"#
                )
            })
            .collect();
        protondb::read_dump(format!("[{}]", reports.join(",")).as_bytes(), &mut b).unwrap();
        let s = b.finish(
            snapshot,
            protondb::Source {
                component: "component/protondb-reports-20261101".into(),
                url: "https://example.invalid/r.tar.gz".into(),
                sha256: "1".repeat(64),
            },
        );
        std::fs::create_dir_all(dir.join("compat")).unwrap();
        std::fs::write(dir.join("compat").join(s.file_name()), s.to_text()).unwrap();
    }

    /// Answers from a script and counts the requests.
    struct Scripted {
        answers: Mutex<Vec<Result<Fetched, CoreError>>>,
        etags: Mutex<Vec<Option<String>>>,
    }

    impl Scripted {
        fn new(answers: Vec<Result<Fetched, CoreError>>) -> Scripted {
            Scripted {
                answers: Mutex::new(answers),
                etags: Mutex::new(vec![]),
            }
        }
        fn asked(&self) -> Vec<Option<String>> {
            self.etags.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl SummaryFetch for Scripted {
        async fn get(&self, _appid: u32, etag: Option<&str>) -> Result<Fetched, CoreError> {
            self.etags.lock().unwrap().push(etag.map(str::to_owned));
            let mut a = self.answers.lock().unwrap();
            if a.is_empty() {
                return Err(CoreError::network("offline"));
            }
            a.remove(0)
        }
    }

    const GOLD: &str = r#"{"bestReportedTier":"platinum","confidence":"strong","score":0.77,"tier":"gold","total":2777,"trendingTier":"platinum"}"#;

    #[tokio::test]
    async fn the_side_car_answers_without_a_live_entry() {
        let d = data();
        write_sidecar(d.path(), "202610", 588_430, &["no"]);
        write_sidecar(d.path(), "202611", 588_430, &["yes", "yes"]);
        let f = Scripted::new(vec![]);
        let h = protondb_hint(d.path(), 588_430, Some(&f), 1000)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (h.tier, h.reports, h.snapshot.as_str()),
            (Rating::Gold, 2, "202611")
        );
        assert!(
            protondb_hint(d.path(), 7, Some(&f), 1000)
                .await
                .unwrap()
                .is_none()
        );
        let none = data();
        assert!(
            protondb_hint(none.path(), 7, Some(&f), 1000)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn live_answers_are_cached_for_seven_days_then_revalidated() {
        let d = data();
        write_sidecar(d.path(), "202611", 1_091_500, &["no"]);
        let f = Scripted::new(vec![
            Ok(Fetched::Fresh {
                etag: Some("\"e1\"".into()),
                body: GOLD.into(),
            }),
            Ok(Fetched::NotModified),
        ]);
        let t0 = 1_000_000;
        let h = protondb_hint(d.path(), 1_091_500, Some(&f), t0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (h.tier, h.reports, h.snapshot.as_str()),
            (Rating::Gold, 2777, "live")
        );
        // Within the TTL: no request.
        protondb_hint(d.path(), 1_091_500, Some(&f), t0 + 3600)
            .await
            .unwrap();
        assert_eq!(f.asked(), [None]);
        // After it: a conditional request; the 304 renews the entry.
        let t1 = t0 + protondb::LIVE_TTL_S;
        let h = protondb_hint(d.path(), 1_091_500, Some(&f), t1)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(h.tier, Rating::Gold);
        assert_eq!(f.asked(), [None, Some("\"e1\"".into())]);
        assert_eq!(read_live(d.path(), 1_091_500).unwrap().checked_at, t1);
        // Offline after another week: the stale answer still speaks.
        let h = protondb_hint(d.path(), 1_091_500, Some(&f), t1 + protondb::LIVE_TTL_S)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(h.snapshot, "live");
    }

    #[tokio::test]
    async fn a_404_or_a_malformed_answer_falls_back_to_the_side_car() {
        let d = data();
        write_sidecar(d.path(), "202611", 10, &["yes", "no"]);
        let f = Scripted::new(vec![
            Ok(Fetched::NotFound),
            Ok(Fetched::Fresh {
                etag: None,
                body: "<html>changed</html>".into(),
            }),
            Ok(Fetched::Fresh {
                etag: None,
                body: r#"{"tier":"pending","total":1}"#.into(),
            }),
        ]);
        let h = protondb_hint(d.path(), 10, Some(&f), 100)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(h.snapshot, "202611");
        // The 404 is cached: no second request within the TTL.
        protondb_hint(d.path(), 10, Some(&f), 200).await.unwrap();
        assert_eq!(f.asked().len(), 1);
        let later = 100 + protondb::LIVE_TTL_S;
        assert_eq!(
            protondb_hint(d.path(), 10, Some(&f), later)
                .await
                .unwrap()
                .unwrap()
                .snapshot,
            "202611"
        );
        assert_eq!(
            protondb_hint(d.path(), 10, Some(&f), later)
                .await
                .unwrap()
                .unwrap()
                .snapshot,
            "202611",
            "a pending tier yields to the side-car"
        );
        assert!(protondb_hint(d.path(), 0, Some(&f), 1).await.is_err());
    }

    /// A one-connection-per-request HTTP server on 127.0.0.1 answering 200 with an ETag, then
    /// 304 to a matching `If-None-Match`.
    fn server() -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!(
            "http://{}/api/v1/reports/summaries/",
            l.local_addr().unwrap()
        );
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (h, s) = (hits.clone(), seen.clone());
        std::thread::spawn(move || {
            for stream in l.incoming().take(3) {
                let Ok(mut stream) = stream else { continue };
                h.fetch_add(1, Ordering::SeqCst);
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = Vec::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push(line.trim_end().to_owned());
                }
                s.lock().unwrap().push(head.join("\n"));
                let inm = head
                    .iter()
                    .any(|l| l.eq_ignore_ascii_case("if-none-match: \"v1\""));
                let resp = if head.first().is_some_and(|l| l.contains("/404.json")) {
                    "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        .to_owned()
                } else if inm {
                    "HTTP/1.1 304 Not Modified\r\netag: \"v1\"\r\nconnection: close\r\n\r\n"
                        .to_owned()
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\netag: \"v1\"\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{GOLD}",
                        GOLD.len()
                    )
                };
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (base, hits, seen)
    }

    #[tokio::test]
    async fn the_http_fetcher_sends_etags_and_paces_requests() {
        let (base, hits, seen) = server();
        let f = HttpFetch::new(&base).unwrap();
        let started = std::time::Instant::now();
        let a = f.get(588_430, None).await.unwrap();
        assert_eq!(
            a,
            Fetched::Fresh {
                etag: Some("\"v1\"".into()),
                body: GOLD.into()
            }
        );
        assert_eq!(
            f.get(588_430, Some("\"v1\"")).await.unwrap(),
            Fetched::NotModified
        );
        assert_eq!(f.get(404, None).await.unwrap(), Fetched::NotFound);
        // Three requests through the shared pacer take at least two intervals.
        assert!(started.elapsed() >= Duration::from_millis(2 * protondb::MIN_INTERVAL_MS - 50));
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        let first = seen.lock().unwrap()[0].clone();
        assert!(
            first.starts_with("GET /api/v1/reports/summaries/588430.json "),
            "{first}"
        );
        assert!(
            first.to_ascii_lowercase().contains("user-agent: wintomac/"),
            "{first}"
        );
    }

    #[test]
    fn anticheat_hints_come_from_the_side_car() {
        let d = data();
        assert!(anticheat_hint(d.path(), 1).unwrap().is_none());
        let s = anticheat::build(
            r#"[{"name":"Siege","status":"Denied","anticheats":["BattlEye"],"storeIds":{"steam":"359550"}}]"#,
            "202610",
            anticheat::Source {
                component: "component/areweanticheatyet-20261024".into(),
                url: "x".into(),
                sha256: "0".repeat(64),
            },
        )
        .unwrap();
        std::fs::create_dir_all(d.path().join("compat")).unwrap();
        std::fs::write(d.path().join("compat").join(s.file_name()), s.to_text()).unwrap();
        let h = anticheat_hint(d.path(), 359_550).unwrap().unwrap();
        assert_eq!(h.label, "Kernel anti-cheat: not supported");
        assert_eq!(h.support, AnticheatSupport::NotSupported);
        assert_eq!(
            h.flags.iter().map(IssueFlag::as_str).collect::<Vec<_>>(),
            ["anticheat-kernel", "anticheat-battleye"]
        );
        assert_eq!(h.anticheats, ["battleye"]);
        assert_eq!(
            anticheat_support(d.path(), 359_550),
            Some(AnticheatSupport::NotSupported)
        );
        assert_eq!(
            anticheat_support(d.path(), 10),
            None,
            "not listed: no verdict"
        );
        let u = anticheat_hint(d.path(), 10).unwrap().unwrap();
        assert_eq!(
            (u.support, u.snapshot.as_str()),
            (AnticheatSupport::Unknown, "202610")
        );
        // A damaged side-car is an integrity error, not a silent "unknown".
        std::fs::write(d.path().join("compat/anticheat-202611.json"), "{").unwrap();
        assert!(anticheat_hint(d.path(), 10).is_err());
        assert_eq!(anticheat_support(d.path(), 359_550), None);
    }

    /// D11: with the setting off there is no fetcher, so nothing is asked, even with no cache.
    #[tokio::test]
    async fn without_the_online_setting_only_the_side_car_answers() {
        let d = data();
        write_sidecar(d.path(), "202611", 588_430, &["yes"]);
        let h = protondb_hint(d.path(), 588_430, None, 1000)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(h.source, Some(HintSource::Sidecar));
        assert_eq!(h.snapshot, "202611");
        assert!(
            protondb_hint(d.path(), 7, None, 1000)
                .await
                .unwrap()
                .is_none()
        );
        assert!(!d.path().join("compat/protondb-live").exists());
    }

    /// D4: the live answer's summary fields; `pending` is a hint only when the side-car has none.
    #[tokio::test]
    async fn live_answers_carry_the_summary_fields_and_pending() {
        let d = data();
        let f = Scripted::new(vec![Ok(Fetched::Fresh {
            etag: None,
            body: GOLD.into(),
        })]);
        let h = protondb_hint(d.path(), 20, Some(&f), 86_400)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(h.source, Some(HintSource::Live));
        assert_eq!(h.confidence.as_deref(), Some("strong"));
        assert_eq!(h.best_tier, Some(Rating::Platinum));
        assert_eq!(h.trending_tier, Some(Rating::Platinum));
        assert_eq!(h.fetched_at.as_deref(), Some("1970-01-02T00:00:00.000Z"));
        assert!(!h.pending);
        let f = Scripted::new(vec![Ok(Fetched::Fresh {
            etag: None,
            body: r#"{"tier":"pending","total":2,"confidence":"low"}"#.into(),
        })]);
        let p = protondb_hint(d.path(), 30, Some(&f), 1)
            .await
            .unwrap()
            .unwrap();
        assert!(p.pending);
        assert_eq!((p.tier, p.reports), (Rating::Untested, 2));
    }

    /// The index row follows each answer, only on a root that has a state database.
    #[test]
    fn answers_refresh_the_compat_hints_row() {
        let d = data();
        let h = ProtonDbHint {
            appid: 5,
            tier: Rating::Silver,
            reports: 3,
            snapshot: "202611".into(),
            source: Some(HintSource::Sidecar),
            confidence: None,
            best_tier: None,
            trending_tier: None,
            oob_rate_milli: None,
            fetched_at: None,
            pending: false,
        };
        index(d.path(), 5, Some(&h), None, 9);
        assert!(!d.path().join("state.sqlite").exists(), "no root, no index");
        let paths = wtm_store::Paths::custom(d.path());
        drop(wtm_store::StateDb::open(&paths.state_db()).unwrap());
        index(d.path(), 5, Some(&h), None, 9);
        let a = AnticheatHintDto {
            appid: 5,
            support: AnticheatSupport::WineProton,
            label: String::new(),
            anticheats: vec![],
            flags: vec![],
            snapshot: "202610".into(),
        };
        index(d.path(), 5, None, Some(&a), 10);
        let db = wtm_store::StateDb::open(&paths.state_db()).unwrap();
        let row = db.compat_hint_get(5).unwrap().unwrap();
        assert_eq!(row.protondb_tier, Some(Rating::Silver));
        assert_eq!(row.anticheat.as_deref(), Some("wine-proton"));
        assert_eq!(row.updated_at, 10);
    }
}
