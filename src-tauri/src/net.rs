//! Shared HTTP layer for sources and playback diagnostics.
//!
//! * One `reqwest` client: TLS verification always on, gzip/deflate,
//!   chunked bodies, up to 10 redirects. reqwest strips `Authorization`,
//!   `Cookie` and `Proxy-Authorization` when a redirect changes scheme, host
//!   or port, so credentials never follow a redirect to another origin.
//! * [`RequestProfile`]: per-source User-Agent / Referer / Origin / headers,
//!   applied identically to catalog requests and to the media engine.
//! * Bounded retries for transient failures only (connect/timeout, 429,
//!   502/503/504), honouring a short `Retry-After`.
//! * Failures are classified ([`HttpFailure`]) instead of collapsing into
//!   "network error", and URLs are redacted before they reach the log.

use std::time::Duration;

use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::error::{AppError, AppResult};
use crate::logging::redact;

/// Default cap for JSON API responses.
pub const JSON_LIMIT: usize = 256 * 1024 * 1024;
/// Cap for downloaded playlists.
pub const PLAYLIST_LIMIT: usize = 2 * 1024 * 1024 * 1024;
pub const DEFAULT_USER_AGENT: &str = concat!("TUNR/", env!("CARGO_PKG_VERSION"));

const RETRIES: u32 = 2;

pub fn build_client() -> AppResult<Client> {
    Ok(builder().build()?)
}

/// The settings every client of the app shares, for one that adds its own.
pub fn builder() -> reqwest::ClientBuilder {
    Client::builder()
        .user_agent(DEFAULT_USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        // Per-read inactivity timeout: slow-but-alive servers may take long overall.
        .read_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::limited(10))
        // Never rewrite Referer on redirects: some sources require a fixed one.
        .referer(false)
        .gzip(true)
        .deflate(true)
}

/// Source-specific request settings. Secret header values (Authorization,
/// Cookie) are stored in the OS vault and merged in at request time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct RequestProfile {
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    pub origin: Option<String>,
    /// Extra non-secret headers.
    pub headers: Vec<(String, String)>,
}

impl RequestProfile {
    /// Header list for a request (the media engine receives the same list).
    pub fn header_pairs(&self, secret_headers: &[(String, String)]) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if let Some(r) = self.referer.as_deref().filter(|s| !s.trim().is_empty()) {
            out.push(("Referer".to_owned(), r.trim().to_owned()));
        }
        if let Some(o) = self.origin.as_deref().filter(|s| !s.trim().is_empty()) {
            out.push(("Origin".to_owned(), o.trim().to_owned()));
        }
        for (k, v) in self.headers.iter().chain(secret_headers) {
            let k = k.trim();
            // Hop-by-hop / transport headers are the client's business.
            if k.is_empty() || ["host", "content-length", "connection", "transfer-encoding"].contains(&k.to_ascii_lowercase().as_str()) {
                continue;
            }
            out.push((k.to_owned(), v.trim().to_owned()));
        }
        out
    }

    pub fn user_agent(&self) -> &str {
        self.user_agent.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_USER_AGENT)
    }

    pub fn apply(&self, req: RequestBuilder, secret_headers: &[(String, String)]) -> RequestBuilder {
        let mut req = req.header(reqwest::header::USER_AGENT, self.user_agent());
        for (k, v) in self.header_pairs(secret_headers) {
            req = req.header(k, v);
        }
        req
    }
}

/// Why an HTTP request failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum HttpFailure {
    InvalidUrl,
    Dns,
    Connect,
    Timeout,
    Tls,
    TooManyRedirects,
    Unauthorized,
    Forbidden,
    NotFound,
    RateLimited,
    ServerError,
    HttpError,
    Interrupted,
    TooLarge,
}

impl HttpFailure {
    pub fn from_status(s: StatusCode) -> Self {
        match s.as_u16() {
            401 | 407 => Self::Unauthorized,
            403 => Self::Forbidden,
            404 | 410 => Self::NotFound,
            429 => Self::RateLimited,
            500..=599 => Self::ServerError,
            _ => Self::HttpError,
        }
    }

    pub fn from_error(e: &reqwest::Error) -> Self {
        if e.is_builder() {
            return Self::InvalidUrl;
        }
        if e.is_redirect() {
            return Self::TooManyRedirects;
        }
        if e.is_timeout() {
            return Self::Timeout;
        }
        let chain = error_chain(e).to_ascii_lowercase();
        // Certificate errors first: rustls messages name the certificate's "DnsName"s,
        // which must not read as a name-resolution failure.
        if chain.contains("certificate") || chain.contains("tls") || chain.contains("ssl") {
            Self::Tls
        } else if chain.contains("dns error") || chain.contains("resolve") || chain.contains("no such host") || chain.contains("name or service") {
            Self::Dns
        } else if e.is_connect() {
            Self::Connect
        } else if e.is_body() || e.is_decode() {
            Self::Interrupted
        } else {
            Self::Connect
        }
    }

    pub fn is_transient(self) -> bool {
        matches!(self, Self::Connect | Self::Timeout | Self::RateLimited | Self::ServerError | Self::Interrupted)
    }

    pub fn describe(self) -> &'static str {
        match self {
            Self::InvalidUrl => "the address is not a valid URL",
            Self::Dns => "the server name could not be found (DNS)",
            Self::Connect => "could not connect to the server",
            Self::Timeout => "the server did not respond in time",
            Self::Tls => "the secure connection failed (certificate or TLS error)",
            Self::TooManyRedirects => "the server redirected too many times",
            Self::Unauthorized => "the server rejected the credentials (401)",
            Self::Forbidden => "access was denied (403)",
            Self::NotFound => "nothing was found at this address (404)",
            Self::RateLimited => "the server is rate limiting requests (429)",
            Self::ServerError => "the server had an internal error (5xx)",
            Self::HttpError => "the server refused the request",
            Self::Interrupted => "the connection dropped during the transfer",
            Self::TooLarge => "the response is larger than allowed",
        }
    }

    /// `describe()` plus the HTTP status, unless the description already names it.
    pub fn message(self, status: Option<u16>) -> String {
        let text = self.describe();
        match status {
            Some(code) if !text.contains(&format!("({code})")) => {
                format!("{} (HTTP {code})", text.trim_end_matches(" (5xx)"))
            }
            _ => text.to_owned(),
        }
    }

    pub fn into_error(self, status: Option<StatusCode>) -> AppError {
        let msg = self.message(status.map(|s| s.as_u16()));
        match self {
            Self::Unauthorized | Self::Forbidden => AppError::Unauthorized(msg),
            Self::InvalidUrl => AppError::InvalidInput(msg),
            _ => AppError::Provider(msg),
        }
    }
}

/// Whether the connection failed or dropped (rather than the server refusing):
/// asking again may well work.
pub fn is_dropped(e: &AppError) -> bool {
    let drops = [HttpFailure::Connect, HttpFailure::Dns, HttpFailure::Timeout, HttpFailure::Interrupted];
    matches!(e, AppError::Provider(m) if drops.iter().any(|f| m == f.describe()))
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(inner) = src {
        s.push_str(": ");
        s.push_str(&inner.to_string());
        src = inner.source();
    }
    s
}

fn retry_after(resp: &Response) -> Option<Duration> {
    let secs: u64 = resp.headers().get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim().parse().ok()?;
    Some(Duration::from_secs(secs.min(5)))
}

/// Sends a GET (rebuilt per attempt) with bounded retries for transient
/// failures. Non-success statuses are returned as classified errors.
pub async fn send(
    client: &Client,
    url: &str,
    profile: &RequestProfile,
    secret_headers: &[(String, String)],
    cancel: &CancellationToken,
) -> AppResult<Response> {
    let mut attempt = 0;
    loop {
        tracing::debug!(url = %redact(url), attempt, "http get");
        let req = profile.apply(client.get(url), secret_headers);
        let outcome = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(AppError::Cancelled),
            r = req.send() => r,
        };
        let (failure, status, wait) = match outcome {
            Ok(resp) if resp.status().is_success() => return Ok(resp),
            Ok(resp) => {
                let status = resp.status();
                (HttpFailure::from_status(status), Some(status), retry_after(&resp))
            }
            Err(e) => (HttpFailure::from_error(&e), None, None),
        };
        if !failure.is_transient() || attempt >= RETRIES {
            return Err(failure.into_error(status));
        }
        attempt += 1;
        let backoff = wait.unwrap_or(Duration::from_millis(400 * 3u64.pow(attempt - 1)));
        tokio::select! {
            () = cancel.cancelled() => return Err(AppError::Cancelled),
            () = tokio::time::sleep(backoff) => {}
        }
    }
}

/// Reads the body chunk by chunk with a size cap, handing each chunk to `sink`.
pub async fn stream_body(
    mut resp: Response,
    limit: usize,
    cancel: &CancellationToken,
    mut sink: impl FnMut(bytes::Bytes) -> AppResult<()>,
) -> AppResult<u64> {
    if resp.content_length().is_some_and(|n| n as usize > limit) {
        return Err(HttpFailure::TooLarge.into_error(None));
    }
    let mut total: u64 = 0;
    loop {
        let chunk = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(AppError::Cancelled),
            c = resp.chunk() => c.map_err(|e| HttpFailure::from_error(&e).into_error(None))?,
        };
        let Some(chunk) = chunk else { return Ok(total) };
        total += chunk.len() as u64;
        if total as usize > limit {
            return Err(HttpFailure::TooLarge.into_error(None));
        }
        sink(chunk)?;
    }
}

/// GET a whole body into memory (bounded).
pub async fn get_bytes(
    client: &Client,
    url: &str,
    profile: &RequestProfile,
    secret_headers: &[(String, String)],
    cancel: &CancellationToken,
    limit: usize,
) -> AppResult<Vec<u8>> {
    let resp = send(client, url, profile, secret_headers, cancel).await?;
    let mut body = Vec::new();
    stream_body(resp, limit, cancel, |c| {
        body.extend_from_slice(&c);
        Ok(())
    })
    .await?;
    Ok(body)
}

/// GET `url` as text with default settings.
pub async fn get_text(client: &Client, url: &str, cancel: &CancellationToken) -> AppResult<String> {
    let bytes = get_bytes(client, url, &RequestProfile::default(), &[], cancel, PLAYLIST_LIMIT).await?;
    Ok(decode_text(&bytes))
}

pub fn parse_json(bytes: &[u8]) -> AppResult<Value> {
    let text = decode_text(bytes);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(trimmed).map_err(|_| AppError::Provider(describe_non_json(trimmed.as_bytes()).into()))
}

/// Explains a body that was expected to be JSON.
pub fn describe_non_json(body: &[u8]) -> &'static str {
    let head = String::from_utf8_lossy(&body[..body.len().min(512)]).trim_start().to_ascii_lowercase();
    if head.starts_with('<') {
        "the server returned a web page instead of data (wrong address, or the service is down)"
    } else if head.starts_with("#extm3u") {
        "the server returned a playlist instead of API data"
    } else {
        "the server returned data TUNR could not read"
    }
}

/// UTF-8 decode, tolerating a BOM and invalid sequences.
pub fn decode_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use crate::testkit::{Reply, TestServer};
    use super::*;

    #[test]
    fn failure_message_names_the_status_once() {
        assert_eq!(HttpFailure::NotFound.message(Some(404)), "nothing was found at this address (404)");
        assert_eq!(HttpFailure::ServerError.message(Some(503)), "the server had an internal error (HTTP 503)");
        assert_eq!(HttpFailure::HttpError.message(Some(418)), "the server refused the request (HTTP 418)");
        assert_eq!(HttpFailure::Timeout.message(None), "the server did not respond in time");
    }

    /// Needs the internet: `cargo test --lib -- --ignored tls_`.
    #[tokio::test]
    #[ignore = "contacts public badssl.com test hosts"]
    async fn tls_verification_rejects_bad_certificates() {
        let client = build_client().unwrap();
        for host in ["https://expired.badssl.com/", "https://self-signed.badssl.com/", "https://wrong.host.badssl.com/"] {
            let started = std::time::Instant::now();
            let err = client.get(host).send().await.expect_err("bad certificate must be refused");
            let failure = HttpFailure::from_error(&err);
            eprintln!("{host}: {failure:?} after {:?}: {}", started.elapsed(), error_chain(&err));
            if matches!(failure, HttpFailure::Timeout | HttpFailure::Connect) && !error_chain(&err).contains("certificate") {
                eprintln!("{host}: unreachable from this network, inconclusive");
                continue;
            }
            assert_eq!(failure, HttpFailure::Tls, "{host}");
        }
        assert!(client.get("https://badssl.com/").send().await.is_ok(), "a valid certificate is accepted");
    }

    #[tokio::test]
    async fn cancelled_request_returns_cancelled() {
        let client = build_client().unwrap();
        let token = CancellationToken::new();
        token.cancel();
        // 192.0.2.0/24 is TEST-NET-1: never routable, so only cancellation can finish this.
        let res = get_text(&client, "http://192.0.2.1/playlist.m3u", &token).await;
        assert!(matches!(res, Err(AppError::Cancelled)));
    }

    #[test]
    fn json_tolerates_bom_and_reports_html() {
        assert_eq!(parse_json(b"\xEF\xBB\xBF {\"a\":1} ").unwrap()["a"], 1);
        let err = parse_json(b"<html>login</html>").unwrap_err();
        assert!(matches!(err, AppError::Provider(m) if m.contains("web page")));
        assert_eq!(parse_json(b"  ").unwrap(), Value::Null);
    }

    #[tokio::test]
    async fn statuses_are_classified_and_transient_ones_retried() {
        let server = TestServer::start(|req| match req.path.as_str() {
            "/401" => Reply::status(401),
            "/403" => Reply::status(403),
            "/404" => Reply::status(404),
            "/flaky" if req.hit == 0 => Reply::status(503),
            "/flaky" => Reply::text(200, "ok"),
            _ => Reply::status(500),
        })
        .await;
        let c = build_client().unwrap();
        let t = CancellationToken::new();
        let get = |p: &str| {
            let url = server.url(p);
            let c = c.clone();
            let t = t.clone();
            async move { get_bytes(&c, &url, &RequestProfile::default(), &[], &t, 1024).await }
        };
        assert!(matches!(get("/401").await, Err(AppError::Unauthorized(m)) if m.contains("401")));
        assert!(matches!(get("/403").await, Err(AppError::Unauthorized(m)) if m.contains("403")));
        assert!(matches!(get("/404").await, Err(AppError::Provider(m)) if m.contains("404")));
        assert_eq!(get("/flaky").await.unwrap(), b"ok", "one 503 is retried");
        assert!(matches!(get("/always500").await, Err(AppError::Provider(m)) if m.contains("500")));
        assert_eq!(server.hits("/always500"), 1 + RETRIES as usize, "retries are bounded");
        assert_eq!(server.hits("/404"), 1, "a 404 is not retried");
    }

    #[tokio::test]
    async fn profile_headers_are_sent_and_credentials_do_not_cross_origins() {
        let other = TestServer::start(|_| Reply::text(200, "landed")).await;
        let target = other.url("/final");
        let origin = TestServer::start(move |req| match req.path.as_str() {
            "/same" => Reply::redirect(302, "/final"),
            "/cross" => Reply::redirect(307, &target),
            _ => Reply::text(200, "landed"),
        })
        .await;
        let c = build_client().unwrap();
        let t = CancellationToken::new();
        let profile = RequestProfile {
            user_agent: Some("TestAgent/1".into()),
            referer: Some("http://portal.example/".into()),
            origin: None,
            headers: vec![("X-Device".into(), "tv".into())],
        };
        let secret = [("Authorization".to_owned(), "Bearer s3cret".to_owned())];
        assert_eq!(get_bytes(&c, &origin.url("/same"), &profile, &secret, &t, 1024).await.unwrap(), b"landed");
        let same = origin.request("/final").unwrap();
        assert_eq!(same.header("user-agent").as_deref(), Some("TestAgent/1"));
        assert_eq!(same.header("referer").as_deref(), Some("http://portal.example/"));
        assert_eq!(same.header("x-device").as_deref(), Some("tv"));
        assert_eq!(same.header("authorization").as_deref(), Some("Bearer s3cret"), "same-origin redirect keeps auth");

        assert_eq!(get_bytes(&c, &origin.url("/cross"), &profile, &secret, &t, 1024).await.unwrap(), b"landed");
        let crossed = other.request("/final").unwrap();
        assert_eq!(crossed.header("authorization"), None, "auth is not forwarded to another origin");
        assert_eq!(crossed.header("user-agent").as_deref(), Some("TestAgent/1"));
    }

    #[tokio::test]
    async fn size_cap_and_connect_failures() {
        let server = TestServer::start(|_| Reply::text(200, &"x".repeat(5000))).await;
        let c = build_client().unwrap();
        let t = CancellationToken::new();
        let big = get_bytes(&c, &server.url("/"), &RequestProfile::default(), &[], &t, 100).await;
        assert!(matches!(big, Err(AppError::Provider(m)) if m.contains("larger")));
        // Nothing listens on port 9 of localhost.
        let refused = get_bytes(&c, "http://127.0.0.1:9/x", &RequestProfile::default(), &[], &t, 100).await;
        assert!(matches!(refused, Err(AppError::Provider(m)) if m.contains("connect")));
    }
}
