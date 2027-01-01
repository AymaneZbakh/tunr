//! HTTP for saving streams: manual redirects that drop secret headers when
//! the stream moves to another origin, byte ranges for resuming, and a small
//! HLS reader for live recordings.
//!
//! TLS certificates are always verified (the client is built with defaults).
//! Errors never carry URLs: they can contain account credentials.

use std::time::Duration;

use reqwest::header::{HeaderName, HeaderValue, CONTENT_TYPE, LOCATION, RANGE, REFERER, USER_AGENT};
use reqwest::{Client, Response, StatusCode, Url};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::playback::request::StreamRequest;

const MAX_REDIRECTS: usize = 10;

/// The client used to save streams: no automatic redirects (they are
/// followed here, so secret headers can be dropped), no transparent
/// decompression (byte ranges must address the stored bytes).
pub fn client() -> AppResult<Client> {
    Ok(Client::builder()
        .user_agent(crate::net::DEFAULT_USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .no_gzip()
        .no_deflate()
        // As the media engine asks: some providers refuse anything else.
        .http1_only()
        .http1_title_case_headers()
        .build()?)
}

/// What went wrong, and whether trying again later can help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Network trouble, a server error, a dropped connection.
    Transient(String),
    /// Refused, missing, or not something TUNR may save.
    Permanent(String),
    /// The server said no to this request (403, 404…). Often passing on live
    /// TV (an expired link, one lost segment): a running recording or cast
    /// tries again, a bounded number of times.
    Refused(String),
    /// No free connection on the source right now.
    Busy(String),
    Cancelled,
}

impl Failure {
    pub fn message(&self) -> &str {
        match self {
            Self::Transient(m) | Self::Permanent(m) | Self::Refused(m) | Self::Busy(m) => m,
            Self::Cancelled => "Cancelled",
        }
    }
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        Failure::Permanent(format!("Could not write the file: {e}"))
    }
}

impl From<AppError> for Failure {
    fn from(e: AppError) -> Self {
        match e {
            AppError::Cancelled => Failure::Cancelled,
            AppError::Network(_) | AppError::Database(_) => Failure::Transient(crate::logging::redact(&e.to_string())),
            AppError::Provider(_) => Failure::Refused(crate::logging::redact(&e.to_string())),
            other => Failure::Permanent(crate::logging::redact(&other.to_string())),
        }
    }
}

fn describe(e: &reqwest::Error) -> String {
    // `without_url`: the address may hold credentials.
    let kind = if e.is_timeout() {
        "the server did not answer in time"
    } else if e.is_connect() {
        "could not connect to the server"
    } else if e.is_body() || e.is_decode() {
        "the connection dropped"
    } else {
        "network error"
    };
    kind.to_owned()
}

pub fn status_failure(status: StatusCode) -> Failure {
    let code = status.as_u16();
    match code {
        // Wrong credentials: asking again only risks a lockout.
        401 => Failure::Permanent(format!("The source refused access (HTTP {code})")),
        403 => Failure::Refused(format!("The source refused access (HTTP {code})")),
        404 | 410 => Failure::Refused(format!("The source no longer has this stream (HTTP {code})")),
        406 => Failure::Refused(format!("The source would not hand this file over for saving (HTTP {code})")),
        408 | 429 | 500..=599 => Failure::Transient(format!("The server answered HTTP {code}")),
        _ => Failure::Refused(format!("The server answered HTTP {code}")),
    }
}

/// A live segment the server no longer has: skipped, not fatal.
pub fn is_gone(status: StatusCode) -> bool {
    matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE)
}

/// Lost segments in a row before the stream is given up (and reopened).
pub const MAX_LOST_SEGMENTS: u32 = 5;

/// An opened response and the address it finally came from.
pub struct Opened {
    pub resp: Response,
    pub url: Url,
}

/// GETs `url` (the stream, or a segment of it) with the request's headers,
/// following redirects by hand. Secret headers go only to the origin of the
/// request's own address, and are dropped for good once a redirect leaves it.
pub async fn open(client: &Client, req: &StreamRequest, url: &str, range_from: Option<u64>, cancel: &CancellationToken) -> Result<Opened, Failure> {
    let mut url = Url::parse(url).map_err(|_| Failure::Permanent("The stream address is not valid".into()))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Failure::Permanent("Only web (HTTP) streams can be saved".into()));
    }
    // Secrets belong to the source's own address: they are sent only to its
    // origin, and never again once a redirect has left it.
    let origin = Url::parse(&req.url).map(|u| u.origin()).unwrap_or_else(|_| url.origin());
    let mut left = false;
    for _ in 0..=MAX_REDIRECTS {
        let mut b = client.get(url.clone()).header(USER_AGENT, &req.user_agent);
        if let Some(r) = &req.referrer {
            b = b.header(REFERER, r);
        }
        for (k, v) in &req.headers {
            if (left || url.origin() != origin) && req.is_secret(k) {
                continue;
            }
            if let (Ok(k), Ok(v)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
                b = b.header(k, v);
            }
        }
        if let Some(from) = range_from {
            b = b.header(RANGE, format!("bytes={from}-"));
        }
        let resp = tokio::select! {
            () = cancel.cancelled() => return Err(Failure::Cancelled),
            r = b.send() => r.map_err(|e| Failure::Transient(describe(&e)))?,
        };
        if resp.status().is_redirection() {
            let next = resp
                .headers()
                .get(LOCATION)
                .and_then(|l| l.to_str().ok())
                .and_then(|l| url.join(l).ok())
                .ok_or_else(|| Failure::Permanent("The server redirected to an invalid address".into()))?;
            if url.scheme() == "https" && next.scheme() != "https" {
                return Err(Failure::Permanent("The server redirected from a secure to an insecure address".into()));
            }
            if next.origin() != origin {
                left = true;
            }
            url = next;
            continue;
        }
        return Ok(Opened { resp, url });
    }
    Err(Failure::Transient("The server redirected too many times".into()))
}

/// The response is an HLS playlist rather than media bytes.
pub fn is_playlist(resp: &Response, url: &Url) -> bool {
    let ct = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    ct.contains("mpegurl") || url.path().to_ascii_lowercase().ends_with(".m3u8")
}

pub fn is_web_page(resp: &Response) -> bool {
    let ct = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    ct.starts_with("text/html")
}

/// Reads a whole (small) body: playlists and HLS segments.
pub async fn body(resp: Response, limit: usize, cancel: &CancellationToken) -> Result<Vec<u8>, Failure> {
    let mut resp = resp;
    let mut out = Vec::new();
    loop {
        let chunk = tokio::select! {
            () = cancel.cancelled() => return Err(Failure::Cancelled),
            c = resp.chunk() => c.map_err(|e| Failure::Transient(describe(&e)))?,
        };
        let Some(chunk) = chunk else { return Ok(out) };
        if out.len() + chunk.len() > limit {
            return Err(Failure::Permanent("The server sent more data than expected".into()));
        }
        out.extend_from_slice(&chunk);
    }
}

/* ------------------------------------------------------------------- HLS */

#[derive(Debug, Clone, PartialEq)]
pub enum Playlist {
    /// Variant streams: (bandwidth, address).
    Master(Vec<(u64, Url)>),
    Media(MediaPlaylist),
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaPlaylist {
    pub first_sequence: u64,
    pub target_duration: f64,
    pub segments: Vec<Url>,
    pub ended: bool,
}

/// Parses an HLS playlist. Encrypted (`#EXT-X-KEY` other than NONE,
/// `#EXT-X-SESSION-KEY`) and fragmented-MP4 playlists are refused: TUNR
/// does not decrypt streams, and only MPEG-TS segments make one playable file.
pub fn parse_playlist(text: &str, base: &Url) -> Result<Playlist, Failure> {
    let text = text.trim_start_matches('\u{feff}');
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err(Failure::Permanent("The server did not return a stream playlist".into()));
    }
    let mut variants = Vec::new();
    let mut pending_bw: Option<u64> = None;
    let mut media = MediaPlaylist { first_sequence: 0, target_duration: 6.0, segments: Vec::new(), ended: false };
    let mut in_segment = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            if !attr(rest, "METHOD").is_some_and(|m| m.eq_ignore_ascii_case("NONE")) {
                return Err(Failure::Permanent("This stream is encrypted; TUNR does not record encrypted streams".into()));
            }
        } else if line.starts_with("#EXT-X-SESSION-KEY") {
            return Err(Failure::Permanent("This stream is encrypted; TUNR does not record encrypted streams".into()));
        } else if line.starts_with("#EXT-X-MAP") {
            return Err(Failure::Permanent("This stream uses a segment format TUNR cannot record".into()));
        } else if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending_bw = Some(attr(rest, "BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0));
        } else if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            media.first_sequence = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            media.target_duration = v.trim().parse::<f64>().unwrap_or(6.0).clamp(1.0, 30.0);
        } else if line.starts_with("#EXTINF") {
            in_segment = true;
        } else if line.starts_with("#EXT-X-ENDLIST") {
            media.ended = true;
        } else if !line.starts_with('#') {
            let Ok(u) = base.join(line) else { continue };
            if let Some(bw) = pending_bw.take() {
                variants.push((bw, u));
            } else if in_segment {
                media.segments.push(u);
                in_segment = false;
            }
        }
    }
    if !variants.is_empty() {
        return Ok(Playlist::Master(variants));
    }
    Ok(Playlist::Media(media))
}

/// An attribute value from an HLS tag's attribute list.
fn attr<'a>(list: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = list;
    while !rest.is_empty() {
        let (key, after) = rest.split_once('=')?;
        let (value, next) = if let Some(q) = after.strip_prefix('"') {
            let end = q.find('"')?;
            (&q[..end], q[end + 1..].trim_start_matches(','))
        } else {
            match after.split_once(',') {
                Some((v, n)) => (v, n),
                None => (after, ""),
            }
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value);
        }
        rest = next;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("http://h/live/x/index.m3u8").unwrap()
    }

    #[test]
    fn reads_master_and_media_playlists() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360\nlow.m3u8\n#EXT-X-STREAM-INF:CODECS=\"a,b\",BANDWIDTH=2400000\nhigh.m3u8\n";
        let Playlist::Master(v) = parse_playlist(master, &base()).unwrap() else { panic!() };
        assert_eq!(v.iter().max_by_key(|(b, _)| *b).unwrap().1.as_str(), "http://h/live/x/high.m3u8");
        let media = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:120\n#EXT-X-KEY:METHOD=NONE\n#EXTINF:4.0,\nseg120.ts\n#EXTINF:4.0,\n/abs/seg121.ts\n";
        let Playlist::Media(m) = parse_playlist(media, &base()).unwrap() else { panic!() };
        assert_eq!((m.first_sequence, m.target_duration, m.ended), (120, 4.0, false));
        assert_eq!(m.segments[1].as_str(), "http://h/abs/seg121.ts");
    }

    #[test]
    fn refuses_encrypted_and_fmp4_playlists() {
        for text in [
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:4,\na.ts\n",
            "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\"\n",
            "#EXTM3U\n#EXT-X-SESSION-KEY:METHOD=AES-128,URI=\"k\"\n#EXT-X-STREAM-INF:BANDWIDTH=1\na.m3u8\n",
            "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4,\na.m4s\n",
            "<html>nope</html>",
        ] {
            assert!(matches!(parse_playlist(text, &base()), Err(Failure::Permanent(_))), "{text}");
        }
    }
}
