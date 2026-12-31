//! Playback diagnosis: when the media engine fails, the stream is fetched the
//! way the engine would fetch it (same User-Agent, Referer and headers) and
//! the first failing stage is identified:
//!
//! URL resolution → connection → authentication → redirect → manifest →
//! media playlist → key → segment → (network fine) decoder / render.
//!
//! Only small reads are made: the first 64 KiB of a stream or segment, whole
//! playlists (capped) and keys. The result says what failed in words a user
//! can act on, and gives the recovery policy what it needs.

use reqwest::{Client, Url};
use serde::Serialize;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use super::request::StreamRequest;
use crate::net::{HttpFailure, RequestProfile};

const HEAD_BYTES: usize = 64 * 1024;
const PLAYLIST_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Stage {
    UrlResolution,
    Connection,
    Authentication,
    Redirect,
    Manifest,
    MediaPlaylist,
    Key,
    Segment,
    Decoder,
    Render,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum StreamFormat {
    Hls,
    MpegTs,
    Mp4,
    Matroska,
    Flv,
    Other,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Diagnosis {
    /// First stage that failed; `None` when every network stage succeeded.
    pub failed_stage: Option<Stage>,
    pub failure: Option<HttpFailure>,
    pub http_status: Option<u16>,
    pub format: StreamFormat,
    /// Plain-language explanation (credentials removed).
    pub message: String,
    /// Stages that were checked and passed.
    pub passed: Vec<Stage>,
    /// HLS details when the stream is HLS.
    pub variants: u32,
    pub encrypted: bool,
    /// The stream ended up on another origin through redirects.
    pub cross_origin_redirect: bool,
}

impl Diagnosis {
    fn new() -> Self {
        Self {
            failed_stage: None,
            failure: None,
            http_status: None,
            format: StreamFormat::Unknown,
            message: String::new(),
            passed: Vec::new(),
            variants: 0,
            encrypted: false,
            cross_origin_redirect: false,
        }
    }

    fn fail(mut self, stage: Stage, failure: Option<HttpFailure>, status: Option<u16>, message: impl Into<String>) -> Self {
        self.failed_stage = Some(stage);
        self.failure = failure;
        self.http_status = status;
        self.message = message.into();
        self
    }

    /// True when the network side is fine and the problem is decoding/rendering.
    pub fn network_ok(&self) -> bool {
        self.failed_stage.is_none()
    }
}

/* ---------------------------------------------------------------- HLS */

#[derive(Debug, Default, PartialEq)]
pub struct Playlist {
    pub master: bool,
    /// (bandwidth, uri) for master playlists.
    pub variants: Vec<(u64, String)>,
    pub segments: Vec<String>,
    /// (method, uri) of the first EXT-X-KEY.
    pub key: Option<(String, Option<String>)>,
    /// EXT-X-MAP init section (fMP4).
    pub map: Option<String>,
    pub endlist: bool,
    pub target_duration: Option<f64>,
}

fn attr<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = line;
    while let Some(pos) = rest.find(name) {
        let before_ok = pos == 0 || matches!(rest.as_bytes()[pos - 1], b',' | b':' | b' ');
        let after = &rest[pos + name.len()..];
        if before_ok && after.starts_with('=') {
            let v = &after[1..];
            return Some(if let Some(q) = v.strip_prefix('"') { q.split('"').next().unwrap_or("") } else { v.split(',').next().unwrap_or("") });
        }
        rest = &rest[pos + name.len()..];
    }
    None
}

pub fn parse_playlist(text: &str) -> Option<Playlist> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    if !lines.next()?.trim_start_matches('\u{feff}').starts_with("#EXTM3U") {
        return None;
    }
    let mut p = Playlist::default();
    let mut pending_bw: Option<u64> = None;
    for line in lines {
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            p.master = true;
            pending_bw = Some(attr(rest, "BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0));
        } else if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            if p.key.is_none() {
                p.key = Some((attr(rest, "METHOD").unwrap_or("NONE").to_owned(), attr(rest, "URI").map(str::to_owned)));
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            p.map = attr(rest, "URI").map(str::to_owned);
        } else if let Some(rest) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            p.target_duration = rest.trim().parse().ok();
        } else if line.starts_with("#EXT-X-ENDLIST") {
            p.endlist = true;
        } else if !line.starts_with('#') {
            match pending_bw.take() {
                Some(bw) => p.variants.push((bw, line.to_owned())),
                None => p.segments.push(line.to_owned()),
            }
        }
    }
    Some(p)
}

/* -------------------------------------------------------------- fetch */

struct Fetched {
    final_url: Url,
    body: Vec<u8>,
}

fn profile_of(req: &StreamRequest) -> (RequestProfile, Vec<(String, String)>) {
    let profile = RequestProfile { user_agent: Some(req.user_agent.clone()), referer: req.referrer.clone(), origin: None, headers: Vec::new() };
    (profile, req.headers.clone())
}

type FetchError = (Option<HttpFailure>, Option<u16>, String);

const MAX_REDIRECTS: usize = 10;

/// The client for requests that carry secrets: it never follows redirects
/// itself, so [`send`] can decide hop by hop which headers go along.
fn manual_redirect_client() -> &'static Client {
    static CLIENT: std::sync::OnceLock<Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        Client::builder()
            .user_agent(crate::net::DEFAULT_USER_AGENT)
            .connect_timeout(std::time::Duration::from_secs(15))
            .read_timeout(std::time::Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .build()
            .expect("HTTP client with default TLS")
    })
}

/// Sends a GET with the request's settings. Secret headers (see
/// [`StreamRequest::is_secret`]) go only to the origin of the request's own
/// address and never again once a redirect has left it; other headers, like
/// the User-Agent, go everywhere, as the media engine sends them.
async fn send(client: &Client, req: &StreamRequest, url: &str, cancel: &CancellationToken) -> Result<reqwest::Response, FetchError> {
    let (profile, headers) = profile_of(req);
    let failed = |e: &reqwest::Error| {
        let f = HttpFailure::from_error(e);
        (Some(f), None, f.describe().to_owned())
    };
    if !req.has_secrets() {
        let builder = profile.apply(client.get(url), &headers);
        return tokio::select! {
            biased;
            () = cancel.cancelled() => Err((None, None, "cancelled".into())),
            r = builder.send() => r.map_err(|e| failed(&e)),
        };
    }
    let invalid = || (Some(HttpFailure::InvalidUrl), None, HttpFailure::InvalidUrl.describe().to_owned());
    let home = Url::parse(&req.url).map_err(|_| invalid())?.origin();
    let mut url = Url::parse(url).map_err(|_| invalid())?;
    let mut left = false;
    for _ in 0..=MAX_REDIRECTS {
        left |= url.origin() != home;
        let hop: Vec<(String, String)> = headers.iter().filter(|(k, _)| !(left && req.is_secret(k))).cloned().collect();
        let builder = profile.apply(manual_redirect_client().get(url.clone()), &hop);
        let resp = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err((None, None, "cancelled".into())),
            r = builder.send() => r.map_err(|e| failed(&e))?,
        };
        if !resp.status().is_redirection() {
            return Ok(resp);
        }
        let next = resp.headers().get(reqwest::header::LOCATION).and_then(|l| l.to_str().ok()).and_then(|l| url.join(l).ok());
        match next {
            Some(next) => url = next,
            None => return Ok(resp), // a 3xx without a usable Location is the answer
        }
    }
    let f = HttpFailure::TooManyRedirects;
    Err((Some(f), None, f.describe().to_owned()))
}

async fn fetch(client: &Client, req: &StreamRequest, url: &str, limit: usize, whole: bool, cancel: &CancellationToken) -> Result<Fetched, (Option<HttpFailure>, Option<u16>, String)> {
    let resp = send(client, req, url, cancel).await?;
    let status = resp.status();
    let final_url = resp.url().clone();
    if !status.is_success() {
        let f = HttpFailure::from_status(status);
        return Err((Some(f), Some(status.as_u16()), f.message(Some(status.as_u16()))));
    }
    let mut resp = resp;
    let mut body = Vec::new();
    loop {
        let chunk = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err((None, None, "cancelled".into())),
            c = tokio::time::timeout(std::time::Duration::from_secs(15), resp.chunk()) => c,
        };
        match chunk {
            Err(_) => {
                if body.is_empty() {
                    return Err((Some(HttpFailure::Timeout), Some(status.as_u16()), "the server accepted the request but sent no data".into()));
                }
                break;
            }
            Ok(Err(e)) => {
                if body.is_empty() {
                    let f = HttpFailure::from_error(&e);
                    return Err((Some(f), Some(status.as_u16()), f.describe().to_owned()));
                }
                break;
            }
            Ok(Ok(None)) => break,
            Ok(Ok(Some(c))) => {
                body.extend_from_slice(&c);
                if body.len() >= limit {
                    if whole {
                        return Err((Some(HttpFailure::TooLarge), Some(status.as_u16()), "the playlist is too large".into()));
                    }
                    body.truncate(limit);
                    break;
                }
            }
        }
    }
    Ok(Fetched { final_url, body })
}

fn sniff(body: &[u8]) -> StreamFormat {
    let b = body.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(body);
    let text_head = String::from_utf8_lossy(&b[..b.len().min(64)]).trim_start().to_owned();
    if text_head.starts_with("#EXTM3U") {
        return StreamFormat::Hls;
    }
    if b.len() >= 189 && b[0] == 0x47 && b[188] == 0x47 || (b.len() < 189 && b.first() == Some(&0x47)) {
        return StreamFormat::MpegTs;
    }
    if b.len() >= 8 && matches!(&b[4..8], b"ftyp" | b"moof" | b"styp" | b"sidx" | b"moov") {
        return StreamFormat::Mp4;
    }
    if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return StreamFormat::Matroska;
    }
    if b.starts_with(b"FLV") {
        return StreamFormat::Flv;
    }
    if b.is_empty() {
        StreamFormat::Unknown
    } else {
        StreamFormat::Other
    }
}

fn stage_for_http(f: HttpFailure, fetching: Stage) -> Stage {
    match f {
        HttpFailure::InvalidUrl | HttpFailure::Dns => Stage::UrlResolution,
        HttpFailure::Connect | HttpFailure::Timeout | HttpFailure::Tls => Stage::Connection,
        HttpFailure::Unauthorized | HttpFailure::Forbidden => Stage::Authentication,
        HttpFailure::TooManyRedirects => Stage::Redirect,
        _ => fetching,
    }
}

fn join(base: &Url, uri: &str) -> Option<Url> {
    base.join(uri).ok()
}

/// Runs the network checks for a stream.
pub async fn diagnose(client: &Client, req: &StreamRequest, cancel: &CancellationToken) -> Diagnosis {
    let d = Diagnosis::new();
    let url = match Url::parse(&req.url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => u,
        Ok(u) => {
            let mut d = d;
            d.format = StreamFormat::Other;
            d.message = format!("{} streams are opened by the media engine directly; no network check is available", u.scheme());
            return d;
        }
        Err(_) => return d.fail(Stage::UrlResolution, Some(HttpFailure::InvalidUrl), None, "the stream address is not a valid URL"),
    };
    let first_stage = if req.looks_hls() { Stage::Manifest } else { Stage::Segment };
    let fetched = match fetch(client, req, url.as_str(), HEAD_BYTES, false, cancel).await {
        Ok(f) => f,
        Err((f, status, msg)) => {
            let stage = f.map_or(first_stage, |f| stage_for_http(f, first_stage));
            return d.fail(stage, f, status, req.redact(&msg));
        }
    };
    let mut d = d;
    d.passed.extend([Stage::UrlResolution, Stage::Connection, Stage::Authentication]);
    if fetched.final_url.origin() != url.origin() {
        d.cross_origin_redirect = true;
    }
    if fetched.final_url != url {
        d.passed.push(Stage::Redirect);
    }
    d.format = sniff(&fetched.body);
    match d.format {
        StreamFormat::Hls => diagnose_hls(client, req, fetched, d, cancel).await,
        StreamFormat::Other if fetched.body.trim_ascii_start().starts_with(b"<") => {
            d.fail(first_stage, None, None, "the server returned a web page instead of a stream (expired account, wrong address or blocked)")
        }
        StreamFormat::Unknown => d.fail(first_stage, Some(HttpFailure::Interrupted), None, "the server answered but sent no data"),
        _ => {
            d.passed.push(first_stage);
            d.message = "the stream is reachable and looks valid; the failure is in decoding or rendering".into();
            d
        }
    }
}

async fn diagnose_hls(client: &Client, req: &StreamRequest, top: Fetched, mut d: Diagnosis, cancel: &CancellationToken) -> Diagnosis {
    // The first read may have been cut at 64 KiB; refetch whole if needed.
    let mut text = String::from_utf8_lossy(&top.body).into_owned();
    let mut base = top.final_url.clone();
    if top.body.len() >= HEAD_BYTES {
        match fetch(client, req, base.as_str(), PLAYLIST_LIMIT, true, cancel).await {
            Ok(f) => text = String::from_utf8_lossy(&f.body).into_owned(),
            Err((f, s, m)) => return d.fail(Stage::Manifest, f, s, req.redact(&m)),
        }
    }
    let Some(mut pl) = parse_playlist(&text) else {
        return d.fail(Stage::Manifest, None, None, "the HLS manifest could not be read");
    };
    d.passed.push(Stage::Manifest);
    if pl.master {
        d.variants = pl.variants.len() as u32;
        let Some((_, uri)) = pl.variants.iter().max_by_key(|(bw, _)| *bw).cloned() else {
            return d.fail(Stage::Manifest, None, None, "the HLS master playlist lists no variants");
        };
        let Some(variant) = join(&base, &uri) else {
            return d.fail(Stage::MediaPlaylist, Some(HttpFailure::InvalidUrl), None, "a variant address in the manifest is invalid");
        };
        match fetch(client, req, variant.as_str(), PLAYLIST_LIMIT, true, cancel).await {
            Ok(f) => {
                base = f.final_url.clone();
                match parse_playlist(&String::from_utf8_lossy(&f.body)) {
                    Some(media) if !media.master => pl = media,
                    _ => return d.fail(Stage::MediaPlaylist, None, None, "the variant playlist could not be read"),
                }
            }
            Err((f, s, m)) => {
                let stage = f.map_or(Stage::MediaPlaylist, |f| stage_for_http(f, Stage::MediaPlaylist));
                return d.fail(stage, f, s, req.redact(&format!("variant playlist: {m}")));
            }
        }
        d.passed.push(Stage::MediaPlaylist);
    }
    if pl.segments.is_empty() {
        return d.fail(Stage::MediaPlaylist, None, None, "the media playlist has no segments (the live stream may be offline)");
    }
    if let Some((method, uri)) = &pl.key {
        if method != "NONE" {
            d.encrypted = true;
            if method != "AES-128" {
                return d.fail(Stage::Key, None, None, format!("the stream uses {method} encryption, which needs a DRM system and can't be played"));
            }
            let Some(key_url) = uri.as_deref().and_then(|u| join(&base, u)) else {
                return d.fail(Stage::Key, None, None, "the encryption key address is missing");
            };
            match fetch(client, req, key_url.as_str(), 1024, true, cancel).await {
                Ok(k) if k.body.len() == 16 => d.passed.push(Stage::Key),
                Ok(k) => return d.fail(Stage::Key, None, None, format!("the decryption key is {} bytes instead of 16", k.body.len())),
                Err((f, s, m)) => {
                    let stage = f.map_or(Stage::Key, |f| stage_for_http(f, Stage::Key));
                    return d.fail(stage, f, s, req.redact(&format!("decryption key: {m}")));
                }
            }
        }
    }
    if let Some(map) = pl.map.as_deref().and_then(|u| join(&base, u)) {
        if let Err((f, s, m)) = fetch(client, req, map.as_str(), HEAD_BYTES, false, cancel).await {
            let stage = f.map_or(Stage::Segment, |f| stage_for_http(f, Stage::Segment));
            return d.fail(stage, f, s, req.redact(&format!("initialisation segment: {m}")));
        }
    }
    // Live playlists: the newest segment; VOD: the first.
    let seg = if pl.endlist { pl.segments.first() } else { pl.segments.last() };
    let Some(seg_url) = seg.and_then(|s| join(&base, s)) else {
        return d.fail(Stage::Segment, Some(HttpFailure::InvalidUrl), None, "a segment address in the playlist is invalid");
    };
    match fetch(client, req, seg_url.as_str(), HEAD_BYTES, false, cancel).await {
        Ok(f) => {
            let fmt = sniff(&f.body);
            if !d.encrypted && matches!(fmt, StreamFormat::Other | StreamFormat::Unknown) && pl.map.is_none() {
                return d.fail(Stage::Segment, None, None, "a segment does not contain playable media");
            }
            d.passed.push(Stage::Segment);
            d.message = "the stream is reachable and its playlists, keys and segments look valid; the failure is in decoding or rendering".into();
            d
        }
        Err((f, s, m)) => {
            let stage = f.map_or(Stage::Segment, |f| stage_for_http(f, Stage::Segment));
            d.fail(stage, f, s, req.redact(&format!("segment: {m}")))
        }
    }
}

/// Secret headers (Authorization, Cookie…) must never follow a stream to
/// another origin. The media engine sends the same headers with every request
/// of a load (redirects, HLS variant playlists, keys, segments), so before it
/// starts, the stream is checked here:
///
/// * the redirect chain is resolved (secrets withheld across origins); if the
///   stream lives elsewhere, the engine gets the final URL without secrets;
/// * an HLS stream's playlists are read; if any variant, rendition, key, init
///   section or segment is on another origin, the engine gets no secrets.
///
/// Without secrets such a stream may be refused by its server; that failure is
/// reported like any other, which is better than handing credentials to a CDN.
/// When the check itself cannot run (network trouble), the request is left as
/// it is: the engine would then reach only the same server.
pub async fn guard_secret_headers(client: &Client, mut req: StreamRequest, cancel: &CancellationToken) -> StreamRequest {
    if !req.has_secrets() || !req.is_http() {
        return req;
    }
    let Ok(start) = Url::parse(&req.url) else { return req };
    // Enough of the body to recognise a playlist (see `sniff`).
    let Ok(top) = fetch(client, &req, &req.url, 64, false, cancel).await else { return req };
    if top.final_url.origin() != start.origin() {
        tracing::info!(title = %req.title, "stream redirects to another server; its secret headers are withheld");
        req.strip_secrets();
        req.url = top.final_url.into();
    } else if sniff(&top.body) == StreamFormat::Hls && hls_leaves_origin(client, &req, top.final_url, &start, cancel).await {
        tracing::info!(title = %req.title, "HLS stream loads parts from another server; its secret headers are withheld");
        req.strip_secrets();
    }
    req
}

/// Playlists read at most when checking where an HLS stream loads from.
const MAX_CHECKED_PLAYLISTS: usize = 16;

/// Whether any address an HLS stream references (through its master and
/// media playlists) is outside the origin of `home`. Playlists that cannot be read are
/// skipped: the engine cannot read them either.
async fn hls_leaves_origin(client: &Client, req: &StreamRequest, top: Url, home: &Url, cancel: &CancellationToken) -> bool {
    let mut queue = vec![top];
    let mut read = 0;
    while let Some(url) = queue.pop() {
        if read == MAX_CHECKED_PLAYLISTS || cancel.is_cancelled() {
            break;
        }
        read += 1;
        let Ok(f) = fetch(client, req, url.as_str(), PLAYLIST_LIMIT, true, cancel).await else { continue };
        if f.final_url.origin() != home.origin() {
            return true;
        }
        let refs = playlist_refs(&String::from_utf8_lossy(&f.body));
        for (uri, nested) in refs {
            let Some(abs) = join(&f.final_url, &uri) else { continue };
            if abs.origin() != home.origin() {
                return true;
            }
            if nested {
                queue.push(abs);
            }
        }
    }
    false
}

/// Every address a playlist references, and whether it is itself a playlist
/// (a variant or an alternative rendition) rather than media, a key or a map.
fn playlist_refs(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut variant_next = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(tag) = line.strip_prefix('#') {
            let nested = tag.starts_with("EXT-X-MEDIA:") || tag.starts_with("EXT-X-I-FRAME-STREAM-INF:");
            if let Some(uri) = attr(tag, "URI") {
                out.push((uri.to_owned(), nested));
            }
            variant_next |= tag.starts_with("EXT-X-STREAM-INF:");
        } else {
            out.push((line.to_owned(), std::mem::take(&mut variant_next)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Reply, TestServer};

    fn request(url: &str) -> StreamRequest {
        StreamRequest {
            url: url.into(),
            user_agent: "TestUA".into(),
            referrer: Some("http://ref.example/".into()),
            headers: vec![],
            secret_headers: vec![],
            live: true,
            alternates: vec![],
            scrub: vec!["s3cret".into()],
            title: "t".into(),
        }
    }

    fn ts(n: usize) -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..n {
            let mut p = vec![0u8; 188];
            p[0] = 0x47;
            v.extend(p);
        }
        v
    }

    #[test]
    fn parses_master_and_media_playlists() {
        let m = parse_playlist("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360\nlow/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2400000,CODECS=\"avc1.4d401f,mp4a.40.2\"\nhigh/index.m3u8\n").unwrap();
        assert!(m.master);
        assert_eq!(m.variants, vec![(800_000, "low/index.m3u8".into()), (2_400_000, "high/index.m3u8".into())]);
        let p = parse_playlist("#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\",IV=0x01\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4,\nseg0.m4s\n#EXTINF:4,\nseg1.m4s\n#EXT-X-ENDLIST\n").unwrap();
        assert_eq!(p.key, Some(("AES-128".into(), Some("key.bin".into()))));
        assert_eq!(p.map.as_deref(), Some("init.mp4"));
        assert_eq!(p.segments.len(), 2);
        assert!(p.endlist);
        assert!(parse_playlist("<html>").is_none());
    }

    #[tokio::test]
    async fn healthy_hls_reaches_the_decoder_stage_with_headers_everywhere() {
        let server = TestServer::start(|r| {
            if r.header("user-agent").as_deref() != Some("TestUA") || r.header("referer").as_deref() != Some("http://ref.example/") {
                return Reply::status(403);
            }
            match r.path.as_str() {
                "/master.m3u8" => Reply::text(200, "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nv/index.m3u8\n"),
                "/v/index.m3u8" => Reply::text(200, "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-KEY:METHOD=AES-128,URI=\"/keys/k1\"\n#EXTINF:2,\nseg1.ts\n#EXTINF:2,\nseg2.ts\n"),
                "/keys/k1" => Reply::bytes(200, vec![7; 16]),
                "/v/seg2.ts" => Reply::bytes(200, vec![1; 4000]), // encrypted bytes
                _ => Reply::status(404),
            }
        })
        .await;
        let client = crate::net::build_client().unwrap();
        let d = diagnose(&client, &request(&server.url("/master.m3u8")), &CancellationToken::new()).await;
        assert!(d.network_ok(), "{d:?}");
        assert_eq!(d.format, StreamFormat::Hls);
        assert!(d.encrypted);
        assert_eq!(d.variants, 1);
        assert!(d.passed.contains(&Stage::Key) && d.passed.contains(&Stage::Segment));
        assert!(server.hits("/keys/k1") == 1 && server.hits("/v/seg2.ts") == 1, "live: newest segment fetched");
    }

    #[tokio::test]
    async fn each_failing_stage_is_named() {
        let server = TestServer::start(|r| match r.path.as_str() {
            "/auth.ts" => Reply::status(401),
            "/forbidden.m3u8" => Reply::status(403),
            "/gone.ts" => Reply::status(404),
            "/loop" => Reply::redirect(302, "/loop"),
            "/page.ts" => Reply::text(200, "<html>expired</html>"),
            "/nokey.m3u8" => Reply::text(200, "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k?token=s3cret\"\n#EXTINF:2,\na.ts\n"),
            "/noseg.m3u8" => Reply::text(200, "#EXTM3U\n#EXTINF:2,\nmissing.ts\n#EXT-X-ENDLIST\n"),
            "/drm.m3u8" => Reply::text(200, "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\"\n#EXTINF:2,\na.ts\n"),
            "/empty.m3u8" => Reply::text(200, "#EXTM3U\n#EXT-X-TARGETDURATION:2\n"),
            "/ok.ts" => Reply::bytes(200, ts(400)),
            _ => Reply::status(404),
        })
        .await;
        let client = crate::net::build_client().unwrap();
        let run = |p: &'static str| {
            let (client, url) = (client.clone(), server.url(p));
            async move { diagnose(&client, &request(&url), &CancellationToken::new()).await }
        };
        assert_eq!(run("/auth.ts").await.failed_stage, Some(Stage::Authentication));
        let f = run("/forbidden.m3u8").await;
        assert_eq!((f.failed_stage, f.http_status), (Some(Stage::Authentication), Some(403)));
        assert_eq!(run("/gone.ts").await.failed_stage, Some(Stage::Segment));
        assert_eq!(run("/loop").await.failed_stage, Some(Stage::Redirect));
        assert!(run("/page.ts").await.message.contains("web page"));
        let k = run("/nokey.m3u8").await;
        assert_eq!(k.failed_stage, Some(Stage::Key));
        assert!(!k.message.contains("s3cret"), "{}", k.message);
        assert_eq!(run("/noseg.m3u8").await.failed_stage, Some(Stage::Segment));
        assert_eq!(run("/drm.m3u8").await.failed_stage, Some(Stage::Key));
        assert_eq!(run("/empty.m3u8").await.failed_stage, Some(Stage::MediaPlaylist));
        let ok = run("/ok.ts").await;
        assert!(ok.network_ok());
        assert_eq!(ok.format, StreamFormat::MpegTs);
        let dns = diagnose(&client, &request("http://no-such-host.invalid/a.ts"), &CancellationToken::new()).await;
        assert_eq!(dns.failed_stage, Some(Stage::UrlResolution), "{dns:?}");
    }

    fn secret_request(url: &str) -> StreamRequest {
        StreamRequest {
            headers: vec![("Authorization".into(), "Bearer tok".into()), ("X-Token".into(), "t0k".into()), ("X-Plain".into(), "1".into())],
            secret_headers: vec!["X-Token".into()],
            ..request(url)
        }
    }

    fn saw_secret(server: &TestServer) -> bool {
        server.requests().iter().any(|r| r.header("authorization").is_some() || r.header("x-token").is_some())
    }

    #[test]
    fn playlist_refs_lists_every_address() {
        let master = "#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",URI=\"audio/en.m3u8\"
#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=1,URI=\"iframes.m3u8\"
#EXT-X-STREAM-INF:BANDWIDTH=1
v/index.m3u8
";
        assert_eq!(playlist_refs(master), vec![("audio/en.m3u8".into(), true), ("iframes.m3u8".into(), true), ("v/index.m3u8".into(), true)]);
        let media = "#EXTM3U
#EXT-X-KEY:METHOD=AES-128,URI=\"k\"
#EXT-X-MAP:URI=\"init.mp4\"
#EXTINF:2,
s1.m4s
";
        assert_eq!(playlist_refs(media), vec![("k".into(), false), ("init.mp4".into(), false), ("s1.m4s".into(), false)]);
    }

    #[tokio::test]
    async fn secrets_stay_when_the_whole_hls_stream_is_on_its_own_server() {
        let server = TestServer::start(|r| match r.path.as_str() {
            "/master.m3u8" => Reply::text(200, "#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=1
v/index.m3u8
"),
            "/v/index.m3u8" => Reply::text(200, "#EXTM3U
#EXT-X-KEY:METHOD=AES-128,URI=\"/k\"
#EXTINF:2,
s1.ts
"),
            _ => Reply::status(404),
        })
        .await;
        let client = crate::net::build_client().unwrap();
        let req = guard_secret_headers(&client, secret_request(&server.url("/master.m3u8")), &CancellationToken::new()).await;
        assert_eq!(req.headers.len(), 3, "{:?}", req.headers);
        assert_eq!(req.url, server.url("/master.m3u8"));
    }

    #[tokio::test]
    async fn secrets_are_withheld_when_hls_parts_live_on_another_server() {
        let cdn = TestServer::start(|_| Reply::bytes(200, vec![0x47; 188])).await;
        let seg = cdn.url("/s1.ts");
        for (name, media) in [
            ("segment", format!("#EXTM3U
#EXTINF:2,
{seg}
")),
            ("key", format!("#EXTM3U
#EXT-X-KEY:METHOD=AES-128,URI=\"{}\"
#EXTINF:2,
s1.ts
", cdn.url("/k"))),
            ("variant", format!("#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=1
{}
", cdn.url("/v.m3u8"))),
        ] {
            let origin = TestServer::start(move |r| match r.path.as_str() {
                "/master.m3u8" => Reply::text(200, "#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=1
v/index.m3u8
"),
                "/v/index.m3u8" => Reply::text(200, &media),
                _ => Reply::status(404),
            })
            .await;
            let client = crate::net::build_client().unwrap();
            let req = guard_secret_headers(&client, secret_request(&origin.url("/master.m3u8")), &CancellationToken::new()).await;
            assert_eq!(req.headers, vec![("X-Plain".to_owned(), "1".to_owned())], "{name}");
            assert!(origin.request("/v/index.m3u8").and_then(|r| r.header("x-token")).is_some(), "{name}: the own server still gets secrets");
        }
        assert!(!saw_secret(&cdn), "the other server never sees a secret");
    }

    #[tokio::test]
    async fn custom_secret_headers_do_not_follow_a_redirect() {
        let other = TestServer::start(|_| Reply::bytes(200, ts(4))).await;
        let target = other.url("/a.ts");
        let origin = TestServer::start(move |_| Reply::redirect(302, &target)).await;
        let client = crate::net::build_client().unwrap();
        let req = guard_secret_headers(&client, secret_request(&origin.url("/a.ts")), &CancellationToken::new()).await;
        assert_eq!(req.url, other.url("/a.ts"));
        assert_eq!(req.headers, vec![("X-Plain".to_owned(), "1".to_owned())]);
        assert!(origin.request("/a.ts").and_then(|r| r.header("x-token")).is_some());
        assert!(!saw_secret(&other), "reqwest alone would have forwarded X-Token");
        assert_eq!(other.request("/a.ts").and_then(|r| r.header("x-plain")).as_deref(), Some("1"));
    }

    #[tokio::test]
    async fn diagnosis_keeps_secrets_on_the_stream_server() {
        let cdn = TestServer::start(|_| Reply::bytes(200, vec![0x47; 188 * 4])).await;
        let media = format!("#EXTM3U
#EXT-X-TARGETDURATION:2
#EXTINF:2,
{}
", cdn.url("/s1.ts"));
        let origin = TestServer::start(move |r| if r.path == "/live.m3u8" { Reply::text(200, &media) } else { Reply::status(404) }).await;
        let client = crate::net::build_client().unwrap();
        let d = diagnose(&client, &secret_request(&origin.url("/live.m3u8")), &CancellationToken::new()).await;
        assert!(d.passed.contains(&Stage::Segment), "{d:?}");
        assert_eq!(cdn.hits("/s1.ts"), 1);
        assert!(!saw_secret(&cdn));
    }
}
