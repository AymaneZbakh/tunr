//! Hands the stream to the TV. The TV never learns the provider's address or
//! credentials: it plays from this computer, at an address with a random
//! token that answers to the TV's own IP only, and TUNR fetches the stream
//! (certificates verified, secret headers kept to their origin, see
//! [`fetch`]).

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE};
use reqwest::{Client, Response, StatusCode, Url};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use super::dlna;
use crate::error::AppResult;
use crate::media::fetch::{self, Failure, MediaPlaylist, Playlist};
use crate::playback::request::StreamRequest;

const MAX_HEAD: usize = 16 * 1024;
const SEGMENT_LIMIT: usize = 64 * 1024 * 1024;
const PLAYLIST_LIMIT: usize = 4 * 1024 * 1024;
/// Times an interrupted stream is reopened without getting anything from it.
const RETRIES: u32 = 5;

/// What is being sent.
pub struct Source {
    http: Client,
    req: StreamRequest,
    url: String,
    hls: bool,
    pub len: Option<u64>,
    pub ranges: bool,
    pub mime: String,
}

impl Source {
    pub fn seekable(&self) -> bool {
        !self.hls && self.ranges && self.len.is_some()
    }

    /// Opens the stream once to learn what it is. `first` is the form that
    /// was playing; the others are tried after it.
    pub async fn probe(http: Client, req: StreamRequest, first: String, cancel: &CancellationToken) -> Result<Self, Failure> {
        let mut forms = vec![first];
        for u in std::iter::once(&req.url).chain(req.alternates.iter()) {
            if !forms.contains(u) {
                forms.push(u.clone());
            }
        }
        let mut last = Failure::Transient("The stream could not be opened".into());
        for url in forms {
            let opened = match fetch::open(&http, &req, &url, (!req.live).then_some(0), cancel).await {
                Ok(o) if o.resp.status().is_success() && !fetch::is_web_page(&o.resp) => o,
                Ok(o) if o.resp.status().is_success() => {
                    last = Failure::Transient("The server returned a web page instead of the stream".into());
                    continue;
                }
                Ok(o) => {
                    last = fetch::status_failure(o.resp.status());
                    continue;
                }
                Err(Failure::Cancelled) => return Err(Failure::Cancelled),
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            let hls = fetch::is_playlist(&opened.resp, &opened.url);
            let ranges = !req.live && opened.resp.status() == StatusCode::PARTIAL_CONTENT;
            let len = if req.live || hls { None } else { total(&opened.resp) };
            let mime = if hls { "video/mpeg".into() } else { mime(&url, &opened.resp) };
            return Ok(Self { http, req, url, hls, len, ranges, mime });
        }
        Err(last)
    }
}

/// The whole size of the file `resp` is (the start of).
fn total(resp: &Response) -> Option<u64> {
    let text = |h| resp.headers().get(h).and_then(|v| v.to_str().ok());
    if resp.status() == StatusCode::PARTIAL_CONTENT {
        return text(CONTENT_RANGE)?.rsplit('/').next()?.trim().parse().ok();
    }
    text(CONTENT_LENGTH)?.parse().ok()
}

fn mime(url: &str, resp: &Response) -> String {
    let path = Url::parse(url).map(|u| u.path().to_ascii_lowercase()).unwrap_or_default();
    let by_name = match path.rsplit('.').next().unwrap_or("") {
        "mp4" | "m4v" => Some("video/mp4"),
        "mkv" => Some("video/x-matroska"),
        "avi" => Some("video/x-msvideo"),
        "mov" => Some("video/quicktime"),
        "webm" => Some("video/webm"),
        "ts" | "mpg" | "mpeg" | "m2ts" => Some("video/mpeg"),
        _ => None,
    };
    if let Some(m) = by_name {
        return m.into();
    }
    let ct = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    match ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "video/mp2t" | "video/vnd.dlna.mpeg-tts" => "video/mpeg".into(),
        m if m.starts_with("video/") && m.bytes().all(|b| b.is_ascii_graphic()) => m.into(),
        _ => "video/mpeg".into(),
    }
}

struct Shared {
    source: Source,
    path: String,
    device: IpAddr,
    cancel: CancellationToken,
    /// The stream being sent now: a new one replaces it, so the provider
    /// never sees more than one connection.
    current: Mutex<CancellationToken>,
    slot: tokio::sync::Mutex<()>,
    error: Mutex<Option<String>>,
}

pub struct Relay {
    shared: Arc<Shared>,
    pub url: String,
}

impl Relay {
    /// Starts serving `source` to `device`, until `cancel`.
    pub async fn start(source: Source, device: IpAddr, cancel: CancellationToken) -> AppResult<Self> {
        // The address of this computer as the device sees it (nothing is sent).
        let probe = std::net::UdpSocket::bind(("0.0.0.0", 0))?;
        probe.connect((device, 9))?;
        let own = probe.local_addr()?.ip();
        let listener = TcpListener::bind((own, 0)).await?;
        let at = listener.local_addr()?;
        let ext = match source.mime.as_str() {
            "video/mp4" => "mp4",
            "video/x-matroska" => "mkv",
            "video/x-msvideo" => "avi",
            _ => "ts",
        };
        let path = format!("/{}/video.{ext}", uuid::Uuid::new_v4().simple());
        let url = format!("http://{at}{path}");
        let shared = Arc::new(Shared {
            source,
            path,
            device,
            cancel,
            current: Mutex::new(CancellationToken::new()),
            slot: tokio::sync::Mutex::new(()),
            error: Mutex::new(None),
        });
        let s = Arc::clone(&shared);
        tokio::spawn(async move {
            loop {
                let (sock, peer) = tokio::select! {
                    () = s.cancel.cancelled() => return,
                    r = listener.accept() => match r {
                        Ok(v) => v,
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    },
                };
                if !allowed(peer, s.device) {
                    continue;
                }
                let s = Arc::clone(&s);
                tokio::spawn(async move {
                    let stop = s.cancel.clone();
                    tokio::select! {
                        () = stop.cancelled() => {}
                        () = serve(&s, sock) => {}
                    }
                });
            }
        });
        Ok(Self { shared, url })
    }

    pub fn source(&self) -> &Source {
        &self.shared.source
    }

    /// Why the stream could not be sent, if it could not.
    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }
}

fn allowed(peer: SocketAddr, device: IpAddr) -> bool {
    peer.ip() == device
}

struct Head {
    get: bool,
    path: String,
    /// First byte, and last.
    range: Option<(u64, Option<u64>)>,
}

async fn read_head(sock: &mut TcpStream) -> Option<Head> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = tokio::time::timeout(Duration::from_secs(10), sock.read(&mut chunk)).await.ok()?.ok()?;
        if n == 0 || buf.len() + n > MAX_HEAD {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    parse_head(&String::from_utf8_lossy(&buf))
}

fn parse_head(text: &str) -> Option<Head> {
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let get = match first.next()? {
        "GET" => true,
        "HEAD" => false,
        _ => return None,
    };
    let path = first.next()?.to_owned();
    let range = lines.find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if !k.trim().eq_ignore_ascii_case("range") {
            return None;
        }
        let (from, to) = v.trim().strip_prefix("bytes=")?.split_once('-')?;
        Some((from.trim().parse().ok()?, to.trim().parse().ok()))
    });
    Some(Head { get, path, range })
}

async fn serve(s: &Shared, mut sock: TcpStream) {
    let _ = sock.set_nodelay(true);
    let Some(head) = read_head(&mut sock).await else { return };
    if head.path != s.path {
        let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        return;
    }
    let src = &s.source;
    let mut h = String::new();
    let (mut from, mut to) = (0, None);
    match src.len.filter(|_| src.seekable()) {
        Some(len) => {
            let wanted = head.range.filter(|(a, b)| b.map_or(true, |b| b >= *a));
            let (a, b) = wanted.unwrap_or((0, None));
            if a >= len {
                let refusal = format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                let _ = sock.write_all(refusal.as_bytes()).await;
                return;
            }
            let last = b.map_or(len - 1, |b| b.min(len - 1));
            if wanted.is_some() {
                h.push_str(&format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{last}/{len}\r\n"));
            } else {
                h.push_str("HTTP/1.1 200 OK\r\n");
            }
            h.push_str(&format!("Accept-Ranges: bytes\r\nContent-Length: {}\r\n", last - a + 1));
            (from, to) = (a, Some(last));
        }
        None => {
            h.push_str("HTTP/1.1 200 OK\r\nAccept-Ranges: none\r\n");
            if let Some(len) = src.len {
                h.push_str(&format!("Content-Length: {len}\r\n"));
                to = len.checked_sub(1);
            }
        }
    }
    let info = dlna::protocol_info(&src.mime, src.seekable());
    let features = info.rsplit(':').next().unwrap_or("").to_owned();
    h.push_str(&format!(
        "Content-Type: {}\r\ncontentFeatures.dlna.org: {features}\r\ntransferMode.dlna.org: Streaming\r\nConnection: close\r\n\r\n",
        src.mime
    ));
    if !head.get {
        let _ = sock.write_all(h.as_bytes()).await;
        return;
    }
    let cancel = s.cancel.child_token();
    std::mem::replace(&mut *s.current.lock().unwrap_or_else(std::sync::PoisonError::into_inner), cancel.clone()).cancel();
    let _slot = s.slot.lock().await;
    if cancel.is_cancelled() || sock.write_all(h.as_bytes()).await.is_err() {
        return;
    }
    let result = if src.hls { send_hls(src, &mut sock, &cancel).await } else { send(src, &mut sock, from, to, &cancel).await };
    if let Err(f) = result {
        if f != Failure::Cancelled {
            *s.error.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(f.message().to_owned());
        }
    }
    let _ = sock.shutdown().await;
}

/// Sends bytes `pos..=last` of the stream (to its end without `last`),
/// reopening it where it stopped if it is interrupted.
async fn send(src: &Source, sock: &mut TcpStream, mut pos: u64, last: Option<u64>, cancel: &CancellationToken) -> Result<(), Failure> {
    let mut tries = 0;
    loop {
        let began = pos;
        let r = send_once(src, sock, &mut pos, last, cancel).await;
        let failure = match r {
            Ok(true) => return Ok(()),
            // Its end: all there is of a file; a live stream only dropped.
            Ok(false) if !src.req.live && last.map_or(true, |l| pos > l) => return Ok(()),
            Ok(false) => Failure::Transient("The stream ended".into()),
            Err(f @ (Failure::Transient(_) | Failure::Refused(_))) => f,
            Err(f) => return Err(f),
        };
        tries = if pos > began { 1 } else { tries + 1 };
        // What was sent cannot be taken back: without ranges there is no way on.
        if tries > RETRIES || (pos > 0 && !src.ranges && !src.req.live) {
            return Err(failure);
        }
        tokio::select! {
            () = cancel.cancelled() => return Err(Failure::Cancelled),
            () = tokio::time::sleep(Duration::from_millis(400 * u64::from(tries))) => {}
        }
    }
}

/// True once there is nothing more to do (all sent, or the TV hung up);
/// false at the stream's own end.
async fn send_once(src: &Source, sock: &mut TcpStream, pos: &mut u64, last: Option<u64>, cancel: &CancellationToken) -> Result<bool, Failure> {
    let from = src.ranges.then_some(*pos);
    let mut opened = fetch::open(&src.http, &src.req, &src.url, from, cancel).await?;
    let status = opened.resp.status();
    if !status.is_success() {
        return Err(fetch::status_failure(status));
    }
    if *pos > 0 && from.is_some() && status != StatusCode::PARTIAL_CONTENT {
        return Err(Failure::Permanent("The server cannot continue this stream".into()));
    }
    loop {
        let chunk = tokio::select! {
            () = cancel.cancelled() => return Err(Failure::Cancelled),
            c = opened.resp.chunk() => c.map_err(|_| Failure::Transient("The connection to the source dropped".into()))?,
        };
        let Some(chunk) = chunk else { return Ok(false) };
        let room = last.map_or(u64::MAX, |l| (l + 1).saturating_sub(*pos));
        let part = &chunk[..chunk.len().min(usize::try_from(room).unwrap_or(usize::MAX))];
        let wrote = tokio::select! {
            () = cancel.cancelled() => return Err(Failure::Cancelled),
            w = sock.write_all(part) => w,
        };
        if wrote.is_err() {
            return Ok(true);
        }
        *pos += part.len() as u64;
        if part.len() as u64 == room {
            return Ok(true);
        }
    }
}

/// Sends an HLS stream as one continuous MPEG-TS stream.
async fn send_hls(src: &Source, sock: &mut TcpStream, cancel: &CancellationToken) -> Result<(), Failure> {
    let mut url = Url::parse(&src.url).map_err(|_| Failure::Permanent("The stream address is not valid".into()))?;
    let mut next: Option<u64> = None;
    let mut tries = 0;
    let mut lost = 0;
    loop {
        let wait = match hls_step(src, sock, &mut url, &mut next, &mut lost, cancel).await {
            Ok(None) => return Ok(()),
            Ok(Some(wait)) => {
                tries = 0;
                wait
            }
            Err(f @ (Failure::Transient(_) | Failure::Refused(_))) => {
                tries += 1;
                if tries > RETRIES {
                    return Err(f);
                }
                1.0
            }
            Err(f) => return Err(f),
        };
        tokio::select! {
            () = cancel.cancelled() => return Err(Failure::Cancelled),
            () = tokio::time::sleep(Duration::from_secs_f64(wait)) => {}
        }
    }
}

/// Sends the segments that are new; how long to wait for more (None: done).
async fn hls_step(src: &Source, sock: &mut TcpStream, url: &mut Url, next: &mut Option<u64>, lost: &mut u32, cancel: &CancellationToken) -> Result<Option<f64>, Failure> {
    let media = media_playlist(src, url, cancel).await?;
    let count = media.segments.len() as u64;
    // A playlist that started over begins again.
    let from = next.filter(|n| *n <= media.first_sequence + count);
    // Live: near the newest, with a little in hand.
    let from = from.unwrap_or(media.first_sequence + if media.ended { 0 } else { count.saturating_sub(3) });
    for (i, seg) in media.segments.iter().enumerate() {
        let seq = media.first_sequence + i as u64;
        if seq < from {
            continue;
        }
        let opened = fetch::open(&src.http, &src.req, seg.as_str(), None, cancel).await?;
        if fetch::is_gone(opened.resp.status()) && *lost < fetch::MAX_LOST_SEGMENTS {
            // One lost segment is a short jump, not the end.
            *lost += 1;
            *next = Some(seq + 1);
            continue;
        }
        if !opened.resp.status().is_success() {
            return Err(fetch::status_failure(opened.resp.status()));
        }
        let data = fetch::body(opened.resp, SEGMENT_LIMIT, cancel).await?;
        let wrote = tokio::select! {
            () = cancel.cancelled() => return Err(Failure::Cancelled),
            w = sock.write_all(&data) => w,
        };
        if wrote.is_err() {
            return Ok(None);
        }
        *lost = 0;
        *next = Some(seq + 1);
    }
    Ok((!media.ended).then_some((media.target_duration / 3.0).max(1.0)))
}

/// The current playlist of segments; `url` moves on to the best variant.
async fn media_playlist(src: &Source, url: &mut Url, cancel: &CancellationToken) -> Result<MediaPlaylist, Failure> {
    for _ in 0..2 {
        let opened = fetch::open(&src.http, &src.req, url.as_str(), None, cancel).await?;
        if !opened.resp.status().is_success() {
            return Err(fetch::status_failure(opened.resp.status()));
        }
        let base = opened.url.clone();
        let text = String::from_utf8_lossy(&fetch::body(opened.resp, PLAYLIST_LIMIT, cancel).await?).into_owned();
        match fetch::parse_playlist(&text, &base)? {
            Playlist::Media(m) => return Ok(m),
            Playlist::Master(v) => {
                let best = v.into_iter().max_by_key(|(bw, _)| *bw).ok_or_else(|| Failure::Permanent("The stream playlist is empty".into()))?;
                *url = best.1;
            }
        }
    }
    Err(Failure::Permanent("The stream playlist could not be followed".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Reply, TestServer};

    fn request(url: String, live: bool) -> StreamRequest {
        StreamRequest {
            url,
            user_agent: "t".into(),
            referrer: None,
            headers: Vec::new(),
            secret_headers: Vec::new(),
            live,
            alternates: Vec::new(),
            scrub: Vec::new(),
            title: "T".into(),
        }
    }

    fn body() -> Vec<u8> {
        (0..5000u32).map(|i| (i % 251) as u8).collect()
    }

    /// Relays to this computer itself, as if it were the TV.
    async fn relay(url: String, live: bool) -> Relay {
        let cancel = CancellationToken::new();
        let src = Source::probe(fetch::client().unwrap(), request(url.clone(), live), url, &cancel).await.unwrap();
        Relay::start(src, "127.0.0.1".parse().unwrap(), cancel).await.unwrap()
    }

    #[tokio::test]
    async fn sends_a_film_with_byte_ranges_and_hides_where_it_comes_from() {
        let up = TestServer::start(|r| {
            let all = body();
            match r.header("range").and_then(|h| h.strip_prefix("bytes=")?.strip_suffix('-')?.parse::<usize>().ok()) {
                Some(from) => Reply::bytes(206, all[from..].to_vec()).header("Content-Range", &format!("bytes {from}-{}/{}", all.len() - 1, all.len())),
                None => Reply::bytes(200, all),
            }
        })
        .await;
        let r = relay(up.url("/movie/user/pass/1.mp4"), false).await;
        assert!(r.source().seekable());
        assert!(!r.url.contains("user") && !r.url.contains("pass") && r.url.ends_with(".mp4"));
        let http = Client::new();
        let all = http.get(&r.url).send().await.unwrap();
        assert_eq!((all.status().as_u16(), all.headers()["content-type"].to_str().unwrap()), (200, "video/mp4"));
        assert_eq!(all.bytes().await.unwrap().to_vec(), body());
        let part = http.get(&r.url).header("Range", "bytes=100-199").send().await.unwrap();
        assert_eq!(part.status().as_u16(), 206);
        assert_eq!(part.headers()["content-range"].to_str().unwrap(), "bytes 100-199/5000");
        assert_eq!(part.bytes().await.unwrap().to_vec(), body()[100..200].to_vec());
        let head = http.head(&r.url).send().await.unwrap();
        assert_eq!(head.headers()["content-length"].to_str().unwrap(), "5000");
        assert_eq!(http.get(&r.url).header("Range", "bytes=9000-").send().await.unwrap().status().as_u16(), 416);
        let wrong = r.url.replace("/video.mp4", "x/video.mp4");
        assert_eq!(http.get(wrong).send().await.unwrap().status().as_u16(), 404);
    }

    #[tokio::test]
    async fn joins_hls_segments_into_one_stream() {
        let up = TestServer::start(|r| match r.path.as_str() {
            "/a.m3u8" => {
                Reply::text(200, "#EXTM3U\n#EXTINF:4,\n1.ts\n#EXTINF:4,\n2.ts\n#EXT-X-ENDLIST\n").header("Content-Type", "application/vnd.apple.mpegurl")
            }
            "/1.ts" => Reply::text(200, "one"),
            _ => Reply::text(200, "two"),
        })
        .await;
        let r = relay(up.url("/a.m3u8"), true).await;
        assert!(!r.source().seekable());
        assert_eq!(Client::new().get(&r.url).send().await.unwrap().text().await.unwrap(), "onetwo");
    }

    #[tokio::test]
    async fn a_lost_segment_does_not_stop_the_tv() {
        let up = TestServer::start(|r| match r.path.as_str() {
            "/a.m3u8" => Reply::text(200, "#EXTM3U\n#EXTINF:4,\n1.ts\n#EXTINF:4,\n2.ts\n#EXTINF:4,\n3.ts\n#EXT-X-ENDLIST\n")
                .header("Content-Type", "application/vnd.apple.mpegurl"),
            "/1.ts" => Reply::text(200, "one"),
            "/2.ts" => Reply::status(404),
            _ => Reply::text(200, "three"),
        })
        .await;
        let r = relay(up.url("/a.m3u8"), true).await;
        assert_eq!(Client::new().get(&r.url).send().await.unwrap().text().await.unwrap(), "onethree");
    }

    #[test]
    fn only_the_device_is_served() {
        let tv: IpAddr = "192.168.1.9".parse().unwrap();
        assert!(allowed("192.168.1.9:5000".parse().unwrap(), tv));
        assert!(!allowed("192.168.1.10:5000".parse().unwrap(), tv));
        assert!(parse_head("POST / HTTP/1.1\r\n\r\n").is_none());
        assert_eq!(parse_head("GET /x HTTP/1.1\r\nRange: bytes=5-\r\n\r\n").unwrap().range, Some((5, None)));
    }
}
