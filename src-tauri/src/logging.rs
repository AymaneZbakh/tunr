//! Logging: `tracing` to a daily-rolling file (and stderr in dev).
//! Every formatted line passes through [`redact`] before it is written, so
//! credentials in URLs, query strings or MAC addresses never reach disk.

use std::io;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{Builder as RollingBuilder, Rotation};
use tracing_subscriber::fmt::{self, MakeWriter};
use tracing_subscriber::prelude::*;
use tracing_subscriber::EnvFilter;

use crate::error::{AppError, AppResult};

static RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    let rule = |re: &str, rep: &'static str| (Regex::new(re).expect("valid redaction regex"), rep);
    vec![
        // scheme://user:pass@host
        rule(r"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s:@]+:[^/\s@]+@", "${1}***:***@"),
        // Xtream-style stream paths: /live/<user>/<pass>/...
        rule(r"(?i)/(live|movie|series|timeshift)/[^/\s]+/[^/\s]+/", "/${1}/***/***/"),
        // The short live form Xtream M3U playlists use: host/<user>/<pass>/<id>[.ext]
        rule(
            r#"(?i)\b([a-z][a-z0-9+.-]*://[^/\s]+)/[^/\s?#]+/[^/\s?#]+/(\d+(?:\.[a-z0-9]{1,5})?)([\s"'?#,;)]|$)"#,
            "${1}/***/***/${2}${3}",
        ),
        // Sensitive query/form parameters.
        rule(
            r"(?i)\b(username|user|password|passwd|pass|pwd|token|access_token|play_token|api_key|apikey|auth|key|mac|sn|serial|signature|sig)=([^&\s\x22']+)",
            "${1}=***",
        ),
        // Sensitive JSON fields.
        rule(r#"(?i)"(username|password|token|mac|api_key|apikey)"\s*:\s*"[^"]*""#, r#""${1}":"***""#),
        // Authorization headers.
        rule(r"(?i)\b(bearer|basic)\s+[a-z0-9._~+/=-]+", "${1} ***"),
        // MAC addresses (Stalker portal identities).
        rule(r"\b(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}\b", "**:**:**:**:**:**"),
    ]
});

/// Removes credentials and device identifiers from free text.
pub fn redact(input: &str) -> String {
    let mut out = input.to_owned();
    for (re, rep) in RULES.iter() {
        if re.is_match(&out) {
            out = re.replace_all(&out, *rep).into_owned();
        }
    }
    out
}

struct RedactingMakeWriter<M>(M);

impl<'a, M: MakeWriter<'a>> MakeWriter<'a> for RedactingMakeWriter<M> {
    type Writer = RedactingWriter<M::Writer>;
    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter(self.0.make_writer())
    }
}

struct RedactingWriter<W>(W);

impl<W: io::Write> io::Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        self.0.write_all(redact(&text).as_bytes())?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Installs the global subscriber. Keep the returned guard alive for the
/// lifetime of the app, or buffered log lines are lost on exit.
pub fn init(log_dir: &Path) -> AppResult<WorkerGuard> {
    std::fs::create_dir_all(log_dir)?;
    let appender = RollingBuilder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix("tunr")
        .filename_suffix("log")
        .max_log_files(7)
        .build(log_dir)
        .map_err(|e| AppError::Internal(format!("log appender: {e}")))?;
    let (file_writer, guard) = tracing_appender::non_blocking(appender);

    let filter = EnvFilter::try_from_env("TUNR_LOG")
        .unwrap_or_else(|_| EnvFilter::new("info,tunr_lib=debug"));

    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_ansi(false).with_writer(RedactingMakeWriter(file_writer)))
        .with(fmt::layer().with_writer(RedactingMakeWriter(io::stderr)))
        .try_init()
        .map_err(|e| AppError::Internal(format!("logger already initialised: {e}")))?;
    Ok(guard)
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn redacts_url_userinfo() {
        assert_eq!(redact("http://alice:s3cret@host:8080/x"), "http://***:***@host:8080/x");
    }

    #[test]
    fn redacts_xtream_paths_and_query() {
        let out = redact("GET http://h:80/live/alice/s3cret/123.ts and /player_api.php?username=alice&password=s3cret&action=x");
        assert!(!out.contains("alice") && !out.contains("s3cret"), "{out}");
        assert!(out.contains("action=x"));
    }

    #[test]
    fn redacts_short_xtream_m3u_urls() {
        for (input, want) in [
            ("open http://h:8080/alice/s3cret/12345.ts failed", "open http://h:8080/***/***/12345.ts failed"),
            ("http://h/alice/s3cret/12345", "http://h/***/***/12345"),
            (r#"url="https://h/alice/s3cret/7.m3u8?x=1""#, r#"url="https://h/***/***/7.m3u8?x=1""#),
        ] {
            assert_eq!(redact(input), want);
        }
        // Longer paths are not this form.
        let s = "http://cdn.example/img/posters/2024/12345.jpg";
        assert_eq!(redact(s), s);
    }

    #[test]
    fn redacts_mac_and_bearer_and_json() {
        let out = redact(r#"mac 00:1A:79:AB:CD:EF Bearer abc.def {"password": "pw1"}"#);
        assert!(!out.contains("AB:CD:EF") && !out.contains("abc.def") && !out.contains("pw1"), "{out}");
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        let s = "loaded 1200 channels from playlist in 35ms; monkey=ok";
        assert_eq!(redact(s), s);
    }
}
