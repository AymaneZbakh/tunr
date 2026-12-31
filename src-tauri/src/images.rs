//! Artwork cache: posters, logos and stills are fetched once by the backend,
//! kept on disk and served to the webview through the `img` protocol
//! (`http://img.localhost/<encoded url>` on Windows).
//!
//! * Grids open instantly after a restart and work offline: the webview's own
//!   HTTP cache is small and evicted unpredictably.
//! * The webview never contacts the hosts a playlist names (its CSP no longer
//!   allows remote images): no cookies, no Referer, no tracking pixels. Only
//!   `http`/`https` addresses are fetched, TLS is always verified, and only
//!   responses that are images (by type or by their first bytes) are kept.
//! * The cache is bounded ([`BUDGET`]); the least recently used files go first.
//! * Failed addresses are remembered for a while, so a dead logo is not
//!   refetched every time a list scrolls past it.
//! * Addresses on this computer or the home network (by name or by number,
//!   after redirects too) are fetched only from hosts one of the user's
//!   sources is on ([`LocalHosts`]): a playlist cannot make TUNR send
//!   requests to a router or other devices.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use reqwest::{Client, ClientBuilder};
use tokio::sync::Semaphore;

/// Disk space the cache may use before the oldest files are removed.
pub const BUDGET: u64 = 512 * 1024 * 1024;
/// Largest image kept (a 4K backdrop is a few MB).
const MAX_IMAGE: usize = 12 * 1024 * 1024;
/// Downloads at once: enough to fill a grid quickly without hammering a host.
const CONCURRENT: usize = 8;
/// How long a failed address is not retried.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);
/// Files written between two budget checks.
const PRUNE_EVERY: u32 = 200;

pub struct ImageCache {
    dir: PathBuf,
    client: Client,
    local: Arc<LocalHosts>,
    permits: Semaphore,
    failed: Mutex<HashMap<String, Instant>>,
    writes: std::sync::atomic::AtomicU32,
}

/// An image ready to serve.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub enum Miss {
    /// Not an http(s) address.
    Refused,
    /// Missing, not an image, too large, or the host is unreachable.
    Unavailable,
}

/// Hosts on this computer or the home network that the user's sources are
/// on: artwork may come from these, and from public addresses.
#[derive(Default)]
pub struct LocalHosts(RwLock<HashSet<String>>);

impl LocalHosts {
    /// Remembers the host of a source's address (only a non-public one matters).
    pub fn learn(&self, url: &reqwest::Url) {
        if let Some(host) = url.host_str() {
            self.0.write().unwrap_or_else(std::sync::PoisonError::into_inner).insert(host.to_ascii_lowercase());
        }
    }

    fn allows(&self, host: &str) -> bool {
        self.0.read().unwrap_or_else(std::sync::PoisonError::into_inner).contains(&host.to_ascii_lowercase())
    }
}

/// Whether an address is on the internet, not this computer, the home or
/// carrier network, or a link-local one (where cloud metadata services live).
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast() || v4.is_multicast() || a == 0 || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_public(IpAddr::V4(v4)),
            None => {
                let first = v6.segments()[0];
                !(v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80)
            }
        },
    }
}

/// Whether artwork may be fetched from this host name or address as written
/// (names are checked again once resolved, by [`GuardedDns`]).
fn host_allowed(url: &reqwest::Url, local: &LocalHosts) -> bool {
    let Some(host) = url.host_str() else { return false };
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let lower = bare.to_ascii_lowercase();
    let local_name = lower == "localhost" || lower.ends_with(".localhost");
    let public = match bare.parse::<IpAddr>() {
        Ok(ip) => is_public(ip),
        Err(_) => !local_name,
    };
    public || local.allows(host)
}

/// Resolves host names, refusing ones that lead to a non-public address
/// unless a source is on that host.
struct GuardedDns(Arc<LocalHosts>);

impl reqwest::dns::Resolve for GuardedDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let local = Arc::clone(&self.0);
        Box::pin(async move {
            let host = name.as_str().to_owned();
            let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            if !local.allows(&host) && addrs.iter().any(|a| !is_public(a.ip())) {
                return Err("artwork from the home network is only fetched from a source's own host".into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

impl ImageCache {
    /// `http` is the app's usual client setup; the cache adds its own guard
    /// against home-network addresses to it.
    pub fn new(dir: PathBuf, http: ClientBuilder, local: Arc<LocalHosts>) -> crate::error::AppResult<Self> {
        let guard = Arc::clone(&local);
        let client = http
            .dns_resolver(Arc::new(GuardedDns(Arc::clone(&local))))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= 10 {
                    attempt.error("too many redirects")
                } else if !host_allowed(attempt.url(), &guard) {
                    attempt.error("redirected to the home network")
                } else {
                    attempt.follow()
                }
            }))
            .build()?;
        Ok(Self { dir, client, local, permits: Semaphore::new(CONCURRENT), failed: Mutex::new(HashMap::new()), writes: 0.into() })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The image at `url`, from disk when cached, else fetched and stored.
    pub async fn get(&self, url: &str) -> Result<Image, Miss> {
        let lower = url.to_ascii_lowercase();
        let Ok(parsed) = reqwest::Url::parse(url) else { return Err(Miss::Refused) };
        if !(lower.starts_with("http://") || lower.starts_with("https://")) || !host_allowed(&parsed, &self.local) {
            return Err(Miss::Refused);
        }
        let path = self.path_for(url);
        if let Some(img) = read_entry(&path, url).await {
            // Mark as recently used (best effort; only eviction order depends on it).
            let p = path.clone();
            let _ = tokio::task::spawn_blocking(move || std::fs::File::options().write(true).open(p).and_then(|f| f.set_modified(SystemTime::now()))).await;
            return Ok(img);
        }
        if self.failed.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(url).is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            return Err(Miss::Unavailable);
        }
        let _permit = self.permits.acquire().await.map_err(|_| Miss::Unavailable)?;
        // Another request may have stored it while this one waited.
        if let Some(img) = read_entry(&path, url).await {
            return Ok(img);
        }
        match self.fetch(url).await {
            Some(img) => {
                if write_entry(&path, url, &img).await.is_ok() && self.writes.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % PRUNE_EVERY == PRUNE_EVERY - 1 {
                    let dir = self.dir.clone();
                    tokio::task::spawn_blocking(move || prune(&dir, BUDGET));
                }
                Ok(img)
            }
            None => {
                let mut failed = self.failed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if failed.len() > 10_000 {
                    failed.retain(|_, at| at.elapsed() < RETRY_AFTER);
                }
                failed.insert(url.to_owned(), Instant::now());
                Err(Miss::Unavailable)
            }
        }
    }

    async fn fetch(&self, url: &str) -> Option<Image> {
        let mut resp = self.client.get(url).timeout(Duration::from_secs(30)).send().await.ok()?;
        if !resp.status().is_success() || resp.content_length().is_some_and(|n| n > MAX_IMAGE as u64) {
            return None;
        }
        let declared = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(|v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.ok()? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > MAX_IMAGE {
                return None;
            }
        }
        let content_type = sniff(&bytes).map(str::to_owned).or_else(|| declared.filter(|t| t.starts_with("image/")))?;
        Some(Image { content_type, bytes })
    }

    fn path_for(&self, url: &str) -> PathBuf {
        let key = format!("{:032x}", fnv1a128(url.as_bytes()));
        self.dir.join(&key[..2]).join(key)
    }

    /// Bytes the cache uses on disk.
    pub fn size(&self) -> u64 {
        files(&self.dir).iter().map(|(_, len, _)| len).sum()
    }

    /// Removes every cached image.
    pub fn clear(&self) -> u32 {
        self.failed.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        let all = files(&self.dir);
        all.iter().filter(|(p, _, _)| std::fs::remove_file(p).is_ok()).count() as u32
    }

    /// Trims the cache to its budget (run at startup).
    pub fn prune(&self) {
        prune(&self.dir, BUDGET);
    }
}

/// Image formats recognised by their first bytes.
fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else if b.len() >= 12 && &b[4..8] == b"ftyp" && matches!(&b[8..12], b"avif" | b"avis") {
        Some("image/avif")
    } else if b.starts_with(&[0, 0, 1, 0]) {
        Some("image/x-icon")
    } else {
        let head = String::from_utf8_lossy(&b[..b.len().min(512)]).to_ascii_lowercase();
        (head.trim_start().starts_with("<svg") || (head.contains("<?xml") && head.contains("<svg"))).then_some("image/svg+xml")
    }
}

fn fnv1a128(bytes: &[u8]) -> u128 {
    bytes.iter().fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d, |h, &b| (h ^ u128::from(b)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b))
}

/* Entry file: url length (u32 LE), url, content type length (u8), content type, bytes.
   The url is stored so a (very unlikely) hash collision is a miss, not a wrong image. */

async fn read_entry(path: &Path, url: &str) -> Option<Image> {
    let data = tokio::fs::read(path).await.ok()?;
    decode(&data, url)
}

fn decode(data: &[u8], url: &str) -> Option<Image> {
    let n = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
    let stored = data.get(4..4 + n)?;
    if stored != url.as_bytes() {
        return None;
    }
    let t = *data.get(4 + n)? as usize;
    let content_type = std::str::from_utf8(data.get(5 + n..5 + n + t)?).ok()?.to_owned();
    Some(Image { content_type, bytes: data.get(5 + n + t..)?.to_vec() })
}

fn encode(url: &str, img: &Image) -> Vec<u8> {
    let ct = &img.content_type.as_bytes()[..img.content_type.len().min(255)];
    let mut out = Vec::with_capacity(5 + url.len() + ct.len() + img.bytes.len());
    out.extend_from_slice(&(url.len() as u32).to_le_bytes());
    out.extend_from_slice(url.as_bytes());
    out.push(ct.len() as u8);
    out.extend_from_slice(ct);
    out.extend_from_slice(&img.bytes);
    out
}

async fn write_entry(path: &Path, url: &str, img: &Image) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| std::io::Error::other("no parent"))?;
    tokio::fs::create_dir_all(parent).await?;
    // Written aside, then renamed: a reader never sees half a file.
    let tmp = path.with_extension(format!("{}.part", uuid::Uuid::new_v4().simple()));
    tokio::fs::write(&tmp, encode(url, img)).await?;
    if let Err(e) = tokio::fs::rename(&tmp, path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    Ok(())
}

/// (path, size, last used) of every entry, partial files included.
fn files(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut out = Vec::new();
    let Ok(shards) = std::fs::read_dir(dir) else { return out };
    for shard in shards.flatten() {
        let Ok(entries) = std::fs::read_dir(shard.path()) else { continue };
        for e in entries.flatten() {
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    out.push((e.path(), m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
                }
            }
        }
    }
    out
}

/// Removes the least recently used files until the cache is under 80% of
/// `budget` (so pruning does not run again after every new image).
fn prune(dir: &Path, budget: u64) {
    let mut all = files(dir);
    let mut total: u64 = all.iter().map(|(_, len, _)| len).sum();
    if total <= budget {
        return;
    }
    all.sort_by_key(|(_, _, used)| *used);
    for (path, len, _) in all {
        if total <= budget / 10 * 8 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// `http://img.localhost/<encoded url>` (or `img://localhost/…`) → the url.
pub fn url_from_request_path(path: &str) -> Option<String> {
    let encoded = path.strip_prefix('/')?;
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok().filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Reply, TestServer};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    /// A cache whose sources are on this computer, like the test servers.
    fn cache(dir: &Path) -> ImageCache {
        let local = Arc::new(LocalHosts::default());
        local.learn(&reqwest::Url::parse("http://127.0.0.1/").unwrap());
        ImageCache::new(dir.to_owned(), crate::net::builder(), local).unwrap()
    }

    #[test]
    fn only_public_addresses_count_as_the_internet() {
        for ip in ["127.0.0.1", "10.0.0.1", "172.16.5.4", "192.168.1.1", "169.254.169.254", "100.100.1.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:192.168.1.1"] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "151.101.1.1", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn home_network_artwork_comes_only_from_a_sources_host() {
        let server = TestServer::start(|r| if r.path == "/hop" { Reply::redirect(302, "http://192.168.1.1/admin.png") } else { Reply::bytes(200, PNG.to_vec()) }).await;
        let dir = tempfile::tempdir().unwrap();
        let stranger = ImageCache::new(dir.path().to_owned(), crate::net::builder(), Arc::default()).unwrap();
        assert_eq!(stranger.get(&server.url("/a.png")).await, Err(Miss::Refused), "no source on this computer");
        assert_eq!(stranger.get("http://localhost/a.png").await, Err(Miss::Refused));
        assert_eq!(stranger.get("http://[::1]/a.png").await, Err(Miss::Refused));
        // A source is here: its artwork loads, but not a redirect onward to the router.
        let ours = cache(dir.path());
        assert!(ours.get(&server.url("/a.png")).await.is_ok());
        assert_eq!(ours.get(&server.url("/hop")).await, Err(Miss::Unavailable));
    }

    #[test]
    fn request_paths_decode_to_the_original_address() {
        assert_eq!(url_from_request_path("/http%3A%2F%2Fh%2Fa%20b.png%3Fx%3D1").as_deref(), Some("http://h/a b.png?x=1"));
        assert_eq!(url_from_request_path("/"), None);
        assert_eq!(url_from_request_path("/%zz"), None);
    }

    #[test]
    fn entries_round_trip_and_reject_another_address() {
        let img = Image { content_type: "image/png".into(), bytes: PNG.to_vec() };
        let data = encode("http://h/a.png", &img);
        assert_eq!(decode(&data, "http://h/a.png"), Some(img));
        assert_eq!(decode(&data, "http://h/b.png"), None);
        assert_eq!(decode(&data[..3], "http://h/a.png"), None);
    }

    #[tokio::test]
    async fn a_cached_poster_shows_after_a_restart_with_the_network_off() {
        let server = TestServer::start(|_| Reply::bytes(200, PNG.to_vec())).await;
        let url = server.url("/poster.png");
        let dir = tempfile::tempdir().unwrap();
        let seen = cache(dir.path()).get(&url).await.unwrap();
        drop(server);
        // Cold start: a new cache on the same folder, and the host is gone.
        assert_eq!(cache(dir.path()).get(&url).await.unwrap(), seen);
        // Never shown before: nothing to serve offline, and no error beyond a miss.
        assert_eq!(cache(dir.path()).get("http://127.0.0.1:9/other.png").await, Err(Miss::Unavailable));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn images_are_fetched_once_then_served_from_disk() {
        let server = TestServer::start(|r| match r.path.as_str() {
            "/a.png" => Reply::bytes(200, PNG.to_vec()).header("content-type", "application/octet-stream"),
            "/page.html" => Reply::text(200, "<html>not an image</html>").header("content-type", "text/html"),
            "/typed" => Reply::bytes(200, vec![1, 2, 3]).header("content-type", "image/x-custom"),
            _ => Reply::status(404),
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let c = cache(dir.path());
        let a = c.get(&server.url("/a.png")).await.unwrap();
        assert_eq!(a.content_type, "image/png", "sniffed, whatever the server says");
        assert_eq!(c.get(&server.url("/a.png")).await.unwrap(), a);
        assert_eq!(server.hits("/a.png"), 1, "the second read came from disk");
        // A new cache on the same folder (an app restart) still has it.
        assert_eq!(cache(dir.path()).get(&server.url("/a.png")).await.unwrap(), a);
        assert_eq!(server.hits("/a.png"), 1);

        assert_eq!(c.get(&server.url("/page.html")).await, Err(Miss::Unavailable));
        assert_eq!(c.get(&server.url("/typed")).await.unwrap().content_type, "image/x-custom");
        assert_eq!(c.get(&server.url("/missing.png")).await, Err(Miss::Unavailable));
        assert_eq!(c.get(&server.url("/missing.png")).await, Err(Miss::Unavailable));
        assert_eq!(server.hits("/missing.png"), 1, "failures are not retried at once");
        for refused in ["file:///C:/Windows/win.ini", r"\\host\share\a.png", "javascript:alert(1)", "ftp://h/a.png"] {
            assert_eq!(c.get(refused).await, Err(Miss::Refused), "{refused}");
        }
        assert!(c.size() > 0);
        assert_eq!(c.clear(), 2);
        assert_eq!(c.size(), 0);
    }

    #[test]
    fn pruning_removes_the_least_recently_used_first() {
        let dir = tempfile::tempdir().unwrap();
        let shard = dir.path().join("ab");
        std::fs::create_dir_all(&shard).unwrap();
        let now = SystemTime::now();
        for (i, age) in [(0, 300), (1, 200), (2, 100), (3, 0)] {
            let p = shard.join(format!("f{i}"));
            std::fs::write(&p, vec![0u8; 100]).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(now - Duration::from_secs(age)).unwrap();
        }
        prune(dir.path(), 300);
        let mut left: Vec<String> = std::fs::read_dir(&shard).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["f2", "f3"], "down to 80% of the budget, oldest first");
    }
}
