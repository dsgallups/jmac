//! The CLI's log output (CLAUDE.md "Logging", WP-1.10): `tracing` events go to stderr as
//! `wintomac: <message> <key>=<value>…` lines (`wintomac: warning: …` for warnings), never to
//! stdout, which carries only the output contract.
//!
//! Owner: Core (WP-1.10).
//!
//! - **Default filter:** `info` for wintomac's own crates (`wintomac*`, `wtm*`), `warn` for
//!   everything else.
//! - **Settings ▸ "Verbose logs"** (`verbose_logs` in `$DATA/config.toml`): `debug` for those crates.
//! - **`WINTOMAC_LOG`** replaces either with a `tracing_subscriber::filter::Targets` directive list
//!   (`debug`, `warn,wtm_supervisor=debug`, `off`); an unparsable value keeps the default.
//! - Secrets never reach a field: tokens are `Secret<String>`, whose `Debug` is redacted.

use std::fmt;
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::LookupSpan;

/// The default directives.
pub const DEFAULT_FILTER: &str = "warn,wintomac=info,wtm=info";

/// The filter under Settings ▸ "Verbose logs".
pub const VERBOSE_FILTER: &str = "warn,wintomac=debug,wtm=debug";

/// The filter for a `WINTOMAC_LOG` value (`None`, empty or unparsable: the default, or
/// [`VERBOSE_FILTER`] with `verbose`).
pub fn filter(value: Option<&str>, verbose: bool) -> Targets {
    let fallback = if verbose {
        VERBOSE_FILTER
    } else {
        DEFAULT_FILTER
    };
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| fallback.parse().unwrap_or_default())
}

/// One line per event: `jmac: [warning: |error: ]<message> <fields>`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Line;

impl<S, N> FormatEvent<S, N> for Line
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut w: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        w.write_str("jmac: ")?;
        match *event.metadata().level() {
            Level::ERROR => w.write_str("error: ")?,
            Level::WARN => w.write_str("warning: ")?,
            _ => {}
        }
        ctx.field_format().format_fields(w.by_ref(), event)?;
        writeln!(w)
    }
}

/// Installs the stderr subscriber for this process (the binary only; tests never call it), with
/// Settings' `verbose_logs`. A second call is a no-op.
pub fn init(verbose: bool) {
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;
    let value = std::env::var("WINTOMAC_LOG").ok();
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .event_format(Line);
    let _ = tracing_subscriber::registry()
        .with(layer)
        .with(filter(value.as_deref(), verbose))
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::layer::SubscriberExt as _;

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn capture(value: Option<&str>, f: impl FnOnce()) -> String {
        let buf = Buf::default();
        let w = buf.clone();
        let layer = tracing_subscriber::fmt::layer()
            .with_writer(move || w.clone())
            .event_format(Line);
        let sub = tracing_subscriber::registry()
            .with(layer)
            .with(filter(value, false));
        tracing::subscriber::with_default(sub, f);
        String::from_utf8(buf.0.lock().unwrap().clone()).unwrap()
    }

    #[test]
    fn lines_carry_the_prefix_the_message_and_the_fields() {
        let out = capture(None, || {
            tracing::info!(target: "wintomac", "template build: canaries 12 ms");
            tracing::warn!(target: "wtm_supervisor::lock", lock = "x", "waiting");
            tracing::info!(target: "hyper::client", "not ours");
            tracing::debug!(target: "wtm_store", "too detailed");
            tracing::info!(target: "wtm_supervisor::session", session = "s1", "re-adopted");
        });
        assert_eq!(
            out,
            "jmac: template build: canaries 12 ms\njmac: warning: waiting lock=\"x\"\njmac: re-adopted session=\"s1\"\n"
        );
    }

    /// Settings ▸ "Verbose logs" opens wintomac's own crates, and `WINTOMAC_LOG` still wins.
    #[test]
    fn verbose_logs_widen_the_default_and_wintomac_log_wins() {
        let filtered = |value: Option<&str>, verbose: bool| {
            filter(value, verbose).would_enable("wtm_store::db", &tracing::Level::DEBUG)
        };
        assert!(!filtered(None, false));
        assert!(filtered(None, true));
        assert!(!filtered(Some("off"), true));
    }

    #[test]
    fn wintomac_log_replaces_the_default_filter() {
        let out = capture(Some("off"), || tracing::error!(target: "wintomac", "x"));
        assert_eq!(out, "");
        let out = capture(Some("wtm_store=debug"), || {
            tracing::debug!(target: "wtm_store::db", "migrations applied");
            tracing::info!(target: "wintomac", "dropped: not in the list");
        });
        assert_eq!(out, "jmac: migrations applied\n");
        // Unparsable: the default.
        let out = capture(Some("=?="), || tracing::info!(target: "wintomac", "kept"));
        assert_eq!(out, "jmac: kept\n");
    }
}
