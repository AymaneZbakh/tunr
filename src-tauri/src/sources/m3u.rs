//! Streaming M3U / M3U Plus parser.
//!
//! [`M3uParser`] is fed raw byte chunks exactly as they arrive from the
//! network or disk and emits [`Item`]s as soon as an entry is complete. Its
//! memory use is bounded: one partial line (capped at [`MAX_LINE`]) plus the
//! entry being assembled, whatever the playlist size. It accepts:
//!
//! * `\n`, `\r\n` and bare `\r` line endings, a UTF-8 BOM, invalid UTF-8
//!   (replaced, never fatal) and lines split across chunks;
//! * `#EXTINF` attributes with double, single or no quotes, commas inside
//!   quoted values, missing durations;
//! * `#EXTGRP`, `#EXTVLCOPT` (user agent / referrer), `#EXTHTTP` (JSON
//!   headers), `#KODIPROP` stream headers;
//! * bare URL lines with no `#EXTINF` (plain M3U).
//!
//! Lines it cannot use are reported as [`Malformed`] (with a redacted
//! snippet) instead of aborting the import. URLs are passed on verbatim:
//! query strings, percent-encoding and signatures are never rewritten.

use serde_json::{json, Map, Value};

use super::{classify, Classified};
use crate::catalog::{CategoryIn, ChannelIn, ContentKind, EpisodeIn, MovieIn, SeriesIn};
use crate::logging::redact;

/// Longest accepted line; longer lines are skipped as malformed.
pub const MAX_LINE: usize = 64 * 1024;
const SNIPPET: usize = 120;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    /// 1-based line number of the URL line.
    pub line: u64,
    pub name: String,
    pub duration: Option<f64>,
    /// `#EXTINF` attributes, keys lowercased, in file order.
    pub attrs: Vec<(String, String)>,
    pub group: Option<String>,
    pub url: String,
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
    /// Other per-entry request headers (`#EXTHTTP`, `#KODIPROP`).
    pub headers: Vec<(String, String)>,
}

impl Entry {
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str()).filter(|v| !v.trim().is_empty())
    }

    pub fn group(&self) -> Option<&str> {
        self.attr("group-title").or(self.group.as_deref()).map(str::trim).filter(|g| !g.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Malformed {
    pub line: u64,
    pub reason: &'static str,
    /// Redacted, truncated copy of the offending line.
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Entry(Entry),
    Malformed(Malformed),
}

#[derive(Default)]
struct Pending {
    line: u64,
    name: String,
    duration: Option<f64>,
    attrs: Vec<(String, String)>,
    group: Option<String>,
    user_agent: Option<String>,
    referrer: Option<String>,
    headers: Vec<(String, String)>,
    has_extinf: bool,
}

#[derive(Default)]
pub struct M3uParser {
    buf: Vec<u8>,
    /// The current line exceeded MAX_LINE; drop bytes until the next break.
    overlong: bool,
    line: u64,
    started: bool,
    pending: Option<Pending>,
    /// Guide address from the `#EXTM3U` header (`url-tvg` / `x-tvg-url`).
    pub epg_url: Option<String>,
    /// The first non-empty line was `#EXTM3U`.
    pub has_header: bool,
    pub bytes: u64,
}

fn snippet(line: &str) -> String {
    let cut: String = line.chars().take(SNIPPET).collect();
    redact(&cut)
}

impl M3uParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds the next chunk; complete items are passed to `out`.
    pub fn feed(&mut self, chunk: &[u8], out: &mut impl FnMut(Item)) {
        self.bytes += chunk.len() as u64;
        let mut start = 0;
        for (i, b) in chunk.iter().enumerate() {
            if *b == b'\n' || *b == b'\r' {
                self.push_bytes(&chunk[start..i]);
                self.end_line(out);
                start = i + 1;
            }
        }
        self.push_bytes(&chunk[start..]);
    }

    /// Flushes the last line and any entry still waiting for its URL.
    pub fn finish(&mut self, out: &mut impl FnMut(Item)) {
        self.end_line(out);
        if let Some(p) = self.pending.take() {
            if p.has_extinf {
                out(Item::Malformed(Malformed { line: p.line, reason: "#EXTINF without a stream URL", snippet: snippet(&p.name) }));
            }
        }
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        if self.overlong || bytes.is_empty() {
            return;
        }
        if self.buf.len() + bytes.len() > MAX_LINE {
            self.overlong = true;
            self.buf.clear();
            return;
        }
        self.buf.extend_from_slice(bytes);
    }

    fn end_line(&mut self, out: &mut impl FnMut(Item)) {
        if self.overlong {
            self.overlong = false;
            self.line += 1;
            out(Item::Malformed(Malformed { line: self.line, reason: "line too long", snippet: String::new() }));
            return;
        }
        if self.buf.is_empty() {
            // An empty line (also the "\n" of a "\r\n" pair); numbering counts "\n" only.
            return;
        }
        self.line += 1;
        let raw = std::mem::take(&mut self.buf);
        let text = String::from_utf8_lossy(&raw);
        let mut line = text.trim();
        if !self.started {
            line = line.trim_start_matches('\u{feff}').trim();
        }
        if !line.is_empty() {
            self.handle(line, out);
        }
        // Reuse the allocation.
        self.buf = raw;
        self.buf.clear();
    }

    fn handle(&mut self, line: &str, out: &mut impl FnMut(Item)) {
        let first = !self.started;
        self.started = true;
        if let Some(rest) = strip_tag(line, "#EXTM3U") {
            if first {
                self.has_header = true;
            }
            let attrs = parse_attrs(rest);
            self.epg_url = attrs
                .iter()
                .find(|(k, _)| k == "url-tvg" || k == "x-tvg-url" || k == "tvg-url")
                .map(|(_, v)| v.split(',').next().unwrap_or(v).trim().to_owned())
                .filter(|v| !v.is_empty())
                .or(self.epg_url.take());
            return;
        }
        if let Some(rest) = strip_tag(line, "#EXTINF:") {
            if let Some(p) = self.pending.take() {
                if p.has_extinf {
                    out(Item::Malformed(Malformed { line: p.line, reason: "#EXTINF without a stream URL", snippet: snippet(&p.name) }));
                }
            }
            let (duration, attrs, name) = parse_extinf(rest);
            let mut p = self.pending.take().unwrap_or_default();
            p.line = self.line;
            p.duration = duration;
            p.attrs = attrs;
            p.name = name;
            p.has_extinf = true;
            self.pending = Some(p);
            return;
        }
        if let Some(rest) = strip_tag(line, "#EXTGRP:") {
            self.pending_mut().group = Some(rest.trim().to_owned()).filter(|g| !g.is_empty());
            return;
        }
        if let Some(rest) = strip_tag(line, "#EXTVLCOPT:") {
            if let Some((k, v)) = rest.split_once('=') {
                let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_owned());
                let p = self.pending_mut();
                match k.as_str() {
                    "http-user-agent" => p.user_agent = Some(v),
                    "http-referrer" | "http-referer" => p.referrer = Some(v),
                    "http-origin" => p.headers.push(("Origin".into(), v)),
                    _ => {}
                }
            }
            return;
        }
        if let Some(rest) = strip_tag(line, "#EXTHTTP:") {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(rest.trim()) {
                let p = self.pending_mut();
                for (k, v) in map {
                    if let Some(v) = v.as_str() {
                        match k.to_ascii_lowercase().as_str() {
                            "user-agent" => p.user_agent = Some(v.to_owned()),
                            "referer" | "referrer" => p.referrer = Some(v.to_owned()),
                            _ => p.headers.push((k, v.to_owned())),
                        }
                    }
                }
            }
            return;
        }
        if let Some(rest) = strip_tag(line, "#KODIPROP:") {
            if let Some((k, v)) = rest.split_once('=') {
                if k.trim().eq_ignore_ascii_case("inputstream.adaptive.stream_headers") || k.trim().eq_ignore_ascii_case("inputstream.adaptive.manifest_headers") {
                    let p = self.pending_mut();
                    for pair in v.split('&') {
                        if let Some((hk, hv)) = pair.split_once('=') {
                            let hv = percent_decode(hv);
                            match hk.trim().to_ascii_lowercase().as_str() {
                                "user-agent" => p.user_agent = Some(hv),
                                "referer" | "referrer" => p.referrer = Some(hv),
                                _ => p.headers.push((hk.trim().to_owned(), hv)),
                            }
                        }
                    }
                }
            }
            return;
        }
        if line.starts_with('#') {
            return; // other directives / comments
        }
        // A URL line.
        let pending = self.pending.take().unwrap_or_default();
        if !looks_like_locator(line) {
            out(Item::Malformed(Malformed { line: self.line, reason: "not a stream address", snippet: snippet(line) }));
            return;
        }
        let name = if pending.name.trim().is_empty() {
            pending.attrs.iter().find(|(k, _)| k == "tvg-name").map(|(_, v)| v.trim().to_owned()).unwrap_or_else(|| name_from_url(line))
        } else {
            pending.name.trim().to_owned()
        };
        out(Item::Entry(Entry {
            line: self.line,
            name,
            duration: pending.duration,
            attrs: pending.attrs,
            group: pending.group,
            url: line.to_owned(),
            user_agent: pending.user_agent,
            referrer: pending.referrer,
            headers: pending.headers,
        }));
    }

    fn pending_mut(&mut self) -> &mut Pending {
        let line = self.line;
        self.pending.get_or_insert_with(|| Pending { line, ..Pending::default() })
    }
}

fn strip_tag<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    (line.len() >= tag.len() && line.is_char_boundary(tag.len()) && line[..tag.len()].eq_ignore_ascii_case(tag)).then(|| &line[tag.len()..])
}

/// Stream addresses: a URL with a known scheme, or a local path.
fn looks_like_locator(s: &str) -> bool {
    if s.chars().any(char::is_whitespace) && !s.contains("://") {
        return false;
    }
    match s.split_once("://") {
        Some((scheme, rest)) => {
            !rest.is_empty()
                && matches!(
                    scheme.to_ascii_lowercase().as_str(),
                    "http" | "https" | "rtmp" | "rtmps" | "rtsp" | "rtp" | "udp" | "mms" | "mmsh" | "srt" | "file"
                )
        }
        None => {
            let b = s.as_bytes();
            // C:\… or \\server\… or /abs/path
            (b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || s.starts_with("\\\\") || s.starts_with('/')
        }
    }
}

fn name_from_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let last = path.trim_end_matches('/').rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = last.rsplit_once('.').map_or(last, |(s, _)| s);
    let decoded = percent_decode(stem);
    if decoded.trim().is_empty() {
        "Untitled".into()
    } else {
        decoded
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `-1 tvg-id="a" group-title="b, c",Name` → (duration, attrs, name).
pub fn parse_extinf(rest: &str) -> (Option<f64>, Vec<(String, String)>, String) {
    // The display name follows the first comma outside quotes.
    let bytes = rest.as_bytes();
    let mut quote: Option<u8> = None;
    let mut split = None;
    for (i, &c) in bytes.iter().enumerate() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, b'"') => quote = Some(b'"'),
            // A single quote opens a value only right after '='.
            (None, b'\'') if i > 0 && bytes[i - 1] == b'=' => quote = Some(b'\''),
            (None, b',') => {
                split = Some(i);
                break;
            }
            _ => {}
        }
    }
    let (head, name) = match split {
        Some(i) => (&rest[..i], rest[i + 1..].trim()),
        // Unbalanced quotes: fall back to the last comma.
        None => match rest.rfind(',') {
            Some(i) => (&rest[..i], rest[i + 1..].trim()),
            None => (rest, ""),
        },
    };
    let head = head.trim_start();
    let dur_end = head.find(|c: char| c.is_whitespace()).unwrap_or(head.len());
    let (duration, attr_text) = match head[..dur_end].parse::<f64>() {
        Ok(d) => (Some(d), &head[dur_end..]),
        Err(_) => (None, head),
    };
    (duration, parse_attrs(attr_text), name.to_owned())
}

/// `key="v" key2='v' key3=v` → pairs (keys lowercased).
pub fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b',') {
            i += 1;
        }
        let key_start = i;
        while i < b.len() && b[i] != b'=' && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b'=' {
            continue; // a bare word: skip it
        }
        let key = s[key_start..i].trim().to_ascii_lowercase();
        i += 1;
        let value = if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
            let q = b[i];
            i += 1;
            let v_start = i;
            while i < b.len() && b[i] != q {
                i += 1;
            }
            let v = &s[v_start..i];
            i = (i + 1).min(b.len());
            v
        } else {
            let v_start = i;
            while i < b.len() && !b[i].is_ascii_whitespace() {
                i += 1;
            }
            &s[v_start..i]
        };
        if !key.is_empty() {
            out.push((key, value.trim().to_owned()));
        }
    }
    out
}

/* --------------------------------------------------------------- mapping */

/// What one entry becomes in the catalog.
#[derive(Debug, Clone)]
pub enum Mapped {
    Channel(ChannelIn),
    Movie(MovieIn),
    /// An episode, with its series (emitted once per series by the caller).
    Episode(SeriesIn, EpisodeIn),
}

/// Rewrites the account's `/{user}/{pass}/` path segments in stream URLs to
/// placeholders, so catalog rows never hold the password. The placeholders
/// are filled from the vault at play time.
#[derive(Debug, Clone, Default)]
pub struct CredentialMask {
    pub username: Option<String>,
    pub password: Option<String>,
}

pub const USER_SLOT: &str = "{tunr:username}";
pub const PASS_SLOT: &str = "{tunr:password}";

impl CredentialMask {
    pub fn mask(&self, url: &str) -> (String, bool) {
        let (Some(u), Some(p)) = (self.username.as_deref(), self.password.as_deref()) else {
            return (url.to_owned(), false);
        };
        if u.is_empty() || p.is_empty() {
            return (url.to_owned(), false);
        }
        let mut out = url.to_owned();
        let mut masked = false;
        let seg = format!("/{u}/{p}/");
        if out.contains(&seg) {
            out = out.replace(&seg, &format!("/{USER_SLOT}/{PASS_SLOT}/"));
            masked = true;
        }
        for (k, v, slot) in [("username", u, USER_SLOT), ("password", p, PASS_SLOT)] {
            let pat = format!("{k}={v}");
            if let Some(pos) = out.find(&pat) {
                let end = pos + pat.len();
                // Whole parameter value only.
                if out[end..].chars().next().map_or(true, |c| c == '&' || c == '#') {
                    out.replace_range(pos..end, &format!("{k}={slot}"));
                    masked = true;
                }
            }
        }
        (out, masked)
    }

    pub fn unmask(&self, url: &str) -> String {
        match (self.username.as_deref(), self.password.as_deref()) {
            (Some(u), Some(p)) => url.replace(USER_SLOT, u).replace(PASS_SLOT, p),
            _ => url.to_owned(),
        }
    }
}

/// Turns a parsed entry into a catalog record.
pub fn map_entry(e: &Entry, mask: &CredentialMask, groups: &super::groups::GroupKinds) -> Mapped {
    let (url, masked) = mask.mask(&e.url);
    let mut locator = Map::new();
    locator.insert("type".into(), json!("url"));
    locator.insert("url".into(), json!(url));
    if masked {
        locator.insert("masked".into(), json!(true));
    }
    if let Some(ua) = &e.user_agent {
        locator.insert("userAgent".into(), json!(ua));
    }
    if let Some(r) = &e.referrer {
        locator.insert("referrer".into(), json!(r));
    }
    if !e.headers.is_empty() {
        locator.insert("headers".into(), json!(e.headers));
    }
    let locator = Value::Object(locator);
    // Raw record: attributes not already mapped to columns, and the line
    // number; never the (credential-bearing) URL.
    const MAPPED: &[&str] = &["tvg-id", "tvg-name", "tvg-logo", "logo", "group-title", "tvg-chno", "channel-number", "catchup-days"];
    let extra: Vec<&(String, String)> = e.attrs.iter().filter(|(k, _)| !MAPPED.contains(&k.as_str())).collect();
    let raw = if extra.is_empty() { json!({ "line": e.line }) } else { json!({ "line": e.line, "attrs": extra }) };
    let source_id = super::stable_id(&url);
    let group = e.group().map(str::to_owned);
    let logo = e.attr("tvg-logo").or_else(|| e.attr("logo")).map(str::to_owned);

    let class = match e.group().and_then(|g| groups.get(g)) {
        // The user's choice for the group, as good as the provider's word.
        Some(&kind) => Classified { kind, source: crate::catalog::ClassSource::Provider },
        None => classify(e),
    };
    match class {
        Classified { kind: ContentKind::Live, source } => Mapped::Channel(ChannelIn {
            source_id,
            name: e.name.clone(),
            number: e.attr("tvg-chno").or_else(|| e.attr("channel-number")).and_then(|n| n.trim().parse().ok()),
            category: group,
            logo,
            epg_id: e.attr("tvg-id").map(str::to_owned),
            // Catch-up days count only with a replay method TUNR can address.
            catchup_days: if crate::media::catchup::m3u_method(e.attr("catchup").or_else(|| e.attr("catchup-type")), e.attr("catchup-source"), &e.url).is_some() {
                e.attr("catchup-days").or_else(|| e.attr("timeshift")).and_then(|d| d.trim().parse().ok()).unwrap_or(0)
            } else {
                0
            },
            locator,
            raw,
            class_source: source,
        }),
        Classified { kind: ContentKind::Movie, source } => {
            // The full provider name is kept: the writer splits the year and reads
            // the language / quality markers that follow it ("(1995) MULTI").
            let (_, year) = crate::ids::split_year(&e.name);
            Mapped::Movie(MovieIn {
                source_id,
                title: e.name.trim().to_owned(),
                year: year.or_else(|| e.attr("year").and_then(|y| y.trim().parse().ok())),
                category: group,
                poster: logo,
                container: extension(&e.url),
                runtime_min: e.duration.filter(|d| *d > 0.0).map(|d| (d / 60.0).round() as i32),
                locator,
                raw,
                class_source: source,
                ..MovieIn::default()
            })
        }
        Classified { kind: ContentKind::Series, source } => {
            let ep = super::episode_marker(&e.name);
            let (series_title, season, number) = match ep {
                Some(m) => (m.series.clone(), m.season, m.episode),
                None => (e.name.clone(), 1, 0),
            };
            let series_title = if series_title.trim().is_empty() { e.name.clone() } else { series_title };
            let series_source = format!("m3u-series:{}", crate::ids::normalize_title(&series_title));
            let series = SeriesIn {
                source_id: series_source.clone(),
                title: series_title.trim().to_owned(),
                category: group,
                poster: logo.clone(),
                raw: json!({}),
                class_source: source,
                ..SeriesIn::default()
            };
            let episode = EpisodeIn {
                series_source_id: series_source,
                source_id,
                season,
                number,
                title: e.name.clone(),
                still: logo,
                container: extension(&e.url),
                locator,
                raw,
                class_source: source,
                ..EpisodeIn::default()
            };
            Mapped::Episode(series, episode)
        }
    }
}

pub fn extension(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let last = path.rsplit('/').next()?;
    let (_, ext) = last.rsplit_once('.')?;
    (1..=5).contains(&ext.len()).then(|| ext.to_ascii_lowercase()).filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Category record for a group title (M3U groups are categories by name).
pub fn category(kind: ContentKind, group: &str) -> CategoryIn {
    CategoryIn { kind, source_id: group.to_owned(), name: group.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::ClassSource;

    fn parse_all(chunks: &[&[u8]]) -> (Vec<Entry>, Vec<Malformed>, M3uParser) {
        let mut p = M3uParser::new();
        let mut entries = Vec::new();
        let mut bad = Vec::new();
        let mut sink = |i: Item| match i {
            Item::Entry(e) => entries.push(e),
            Item::Malformed(m) => bad.push(m),
        };
        for c in chunks {
            p.feed(c, &mut sink);
        }
        p.finish(&mut sink);
        (entries, bad, p)
    }

    const SAMPLE: &str = "\u{feff}#EXTM3U url-tvg=\"http://epg.example/guide.xml\"\r\n\
#EXTINF:-1 tvg-id=\"news.uk\" tvg-name=\"News HD\" tvg-logo=\"http://l/n.png\" group-title=\"News, UK\",News HD\r\n\
http://h.example/live/u/p/1.ts\r\n\
#EXTINF:-1 tvg-id='sport' group-title=Sports,Sport 1\n\
#EXTVLCOPT:http-user-agent=Mozilla/5.0\n\
#EXTVLCOPT:http-referrer=http://ref.example/\n\
https://cdn.example/hls/sport.m3u8?token=a%2Fb&sig=xyz==\n\
#EXTINF:-1,Broken entry\n\
#EXTINF:0 group-title=\"Movies\",Heat (1995)\n\
http://h.example/movie/u/p/77.mkv\n\
not a url at all\n\
http://bare.example/path/Plain%20Stream.ts\n";

    #[test]
    fn parses_attributes_options_and_malformed_lines() {
        let (entries, bad, p) = parse_all(&[SAMPLE.as_bytes()]);
        assert!(p.has_header);
        assert_eq!(p.epg_url.as_deref(), Some("http://epg.example/guide.xml"));
        assert_eq!(entries.len(), 4);
        let news = &entries[0];
        assert_eq!(news.name, "News HD");
        assert_eq!(news.group(), Some("News, UK"), "commas inside quotes stay in the value");
        assert_eq!(news.attr("tvg-id"), Some("news.uk"));
        assert_eq!(news.duration, Some(-1.0));
        let sport = &entries[1];
        assert_eq!(sport.attr("tvg-id"), Some("sport"));
        assert_eq!(sport.group(), Some("Sports"));
        assert_eq!(sport.user_agent.as_deref(), Some("Mozilla/5.0"));
        assert_eq!(sport.referrer.as_deref(), Some("http://ref.example/"));
        assert_eq!(sport.url, "https://cdn.example/hls/sport.m3u8?token=a%2Fb&sig=xyz==", "query kept verbatim");
        assert_eq!(entries[2].name, "Heat (1995)");
        assert_eq!(entries[3].name, "Plain Stream");
        assert_eq!(bad.len(), 2);
        assert!(bad.iter().any(|m| m.reason.contains("without a stream URL")));
        assert!(bad.iter().any(|m| m.reason == "not a stream address"));
    }

    #[test]
    fn any_chunking_gives_the_same_result() {
        let whole = parse_all(&[SAMPLE.as_bytes()]);
        for size in [1, 2, 3, 7, 64] {
            let chunks: Vec<&[u8]> = SAMPLE.as_bytes().chunks(size).collect();
            let split = parse_all(&chunks);
            assert_eq!(split.0, whole.0, "chunk size {size}");
            assert_eq!(split.1, whole.1, "chunk size {size}");
        }
    }

    #[test]
    fn invalid_utf8_and_overlong_lines_are_not_fatal() {
        let mut data = b"#EXTM3U\n#EXTINF:-1,Caf\xe9\nhttp://a/1.ts\n".to_vec();
        data.extend(std::iter::repeat_n(b'x', MAX_LINE + 10));
        data.extend(b"\n#EXTINF:-1,After\nhttp://a/2.ts\n");
        let (entries, bad, _) = parse_all(&[&data]);
        assert_eq!(entries.len(), 2);
        assert!(entries[0].name.starts_with("Caf"));
        assert_eq!(entries[1].name, "After");
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].reason, "line too long");
    }

    #[test]
    fn credentials_are_masked_and_restored() {
        let mask = CredentialMask { username: Some("alice".into()), password: Some("pw1".into()) };
        let (m, masked) = mask.mask("http://h:8080/movie/alice/pw1/77.mkv");
        assert!(masked);
        assert!(!m.contains("pw1"));
        assert_eq!(mask.unmask(&m), "http://h:8080/movie/alice/pw1/77.mkv");
        let (q, masked) = mask.mask("http://h/stream?username=alice&password=pw1&id=3");
        assert!(masked && !q.contains("pw1"));
        assert_eq!(mask.unmask(&q), "http://h/stream?username=alice&password=pw1&id=3");
        // Partial matches are left alone.
        let (r, masked) = mask.mask("http://h/stream?password=pw12");
        assert!(!masked);
        assert_eq!(r, "http://h/stream?password=pw12");
    }

    #[test]
    fn maps_entries_by_class() {
        let (entries, _, _) = parse_all(&[SAMPLE.as_bytes()]);
        let mask = CredentialMask { username: Some("u".into()), password: Some("p".into()) };
        match map_entry(&entries[0], &mask, &Default::default()) {
            Mapped::Channel(c) => {
                assert_eq!(c.class_source, ClassSource::Url);
                assert_eq!(c.epg_id.as_deref(), Some("news.uk"));
                assert!(c.locator["masked"].as_bool().unwrap());
                assert!(!c.raw.to_string().contains("/u/p/"));
            }
            other => panic!("expected channel, got {other:?}"),
        }
        match map_entry(&entries[1], &mask, &Default::default()) {
            Mapped::Channel(c) => {
                assert_eq!(c.class_source, ClassSource::Default);
                assert_eq!(c.locator["userAgent"], "Mozilla/5.0");
            }
            other => panic!("expected channel, got {other:?}"),
        }
        match map_entry(&entries[2], &mask, &Default::default()) {
            Mapped::Movie(m) => {
                assert!(m.title.starts_with("Heat (1995)"), "{}", m.title);
                assert_eq!(m.year, Some(1995));
                assert_eq!(m.container.as_deref(), Some("mkv"));
                assert_eq!(m.class_source, ClassSource::Url);
            }
            other => panic!("expected movie, got {other:?}"),
        }
    }
}
