//! What the media engine is asked to open: the URL plus every request
//! setting the source needs (User-Agent, Referer, headers), alternates to try
//! when the first form fails, and the secrets to scrub from any message.
//!
//! Locators stored in the catalog never contain credentials; they are
//! completed here, at play time, from the source's vault entry.

use serde_json::Value;

use crate::catalog::ContentKind;
use crate::error::{AppError, AppResult};
use crate::sources::m3u::CredentialMask;
use crate::sources::{detect, xtream, Origin, SourceSpec};

#[derive(Clone, PartialEq)]
pub struct StreamRequest {
    pub url: String,
    pub user_agent: String,
    pub referrer: Option<String>,
    /// Non-UA, non-Referer headers, including secret ones.
    pub headers: Vec<(String, String)>,
    /// Header names whose values are secrets (never logged, never sent across origins).
    pub secret_headers: Vec<String>,
    pub live: bool,
    /// Other forms of the same stream (e.g. HLS instead of MPEG-TS).
    pub alternates: Vec<String>,
    /// Strings that must never appear in logs or error messages.
    pub scrub: Vec<String>,
    pub title: String,
}

impl std::fmt::Debug for StreamRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamRequest")
            .field("url", &self.redact(&self.url))
            .field("live", &self.live)
            .field("alternates", &self.alternates.len())
            .field("headers", &self.headers.iter().map(|(k, _)| k).collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl StreamRequest {
    /// Removes this request's secrets (and generic credential patterns) from text.
    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for s in self.scrub.iter().filter(|s| s.len() >= 3) {
            out = out.replace(s.as_str(), "***");
            let enc = percent_encode(s);
            if enc != *s {
                out = out.replace(&enc, "***");
            }
        }
        crate::logging::redact(&out)
    }

    /// Whether `name` must stay on the stream's own origin: the source's
    /// vault headers, and credentials whatever their source (a playlist's
    /// `#EXTHTTP` may carry a Cookie or Authorization too).
    pub fn is_secret(&self, name: &str) -> bool {
        ALWAYS_SECRET.iter().any(|s| s.eq_ignore_ascii_case(name)) || self.secret_headers.iter().any(|s| s.eq_ignore_ascii_case(name))
    }

    pub fn has_secrets(&self) -> bool {
        self.headers.iter().any(|(k, _)| self.is_secret(k))
    }

    /// Drops every secret header (see [`Self::is_secret`]).
    pub fn strip_secrets(&mut self) {
        let kept = std::mem::take(&mut self.headers).into_iter().filter(|(k, _)| !self.is_secret(k)).collect();
        self.headers = kept;
    }

    pub fn is_http(&self) -> bool {
        let l = self.url.to_ascii_lowercase();
        l.starts_with("http://") || l.starts_with("https://")
    }

    pub fn looks_hls(&self) -> bool {
        let path = self.url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
        path.ends_with(".m3u8") || path.ends_with(".m3u")
    }
}

/// Headers that are always secret, whatever the source says.
const ALWAYS_SECRET: &[&str] = &["authorization", "cookie", "proxy-authorization"];

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn kind_of(v: &Value) -> Option<ContentKind> {
    match v.get("kind")?.as_str()? {
        "live" => Some(ContentKind::Live),
        "movie" => Some(ContentKind::Movie),
        "series" => Some(ContentKind::Series),
        _ => None,
    }
}

/// Builds the request for a stored locator.
pub fn resolve(spec: &SourceSpec, locator: &Value, kind: ContentKind, title: &str) -> AppResult<StreamRequest> {
    let profile = spec.profile();
    let mut req = StreamRequest {
        url: String::new(),
        user_agent: profile.user_agent().to_owned(),
        referrer: profile.referer.clone().filter(|r| !r.trim().is_empty()),
        headers: Vec::new(),
        secret_headers: spec.secret_headers().iter().map(|(k, _)| k.clone()).collect(),
        live: kind == ContentKind::Live,
        alternates: Vec::new(),
        scrub: Vec::new(),
        title: title.to_owned(),
    };
    for (k, v) in profile.header_pairs(spec.secret_headers()) {
        if k.eq_ignore_ascii_case("referer") {
            continue; // carried separately
        }
        req.headers.push((k, v));
    }
    req.scrub.extend(spec.secret_headers().iter().map(|(_, v)| v.clone()));

    match locator.get("type").and_then(Value::as_str) {
        Some("url") => {
            let stored = locator.get("url").and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput("stream address missing".into()))?;
            let mask = match spec {
                SourceSpec::M3u { origin: Origin::Url(u), .. } => detect::xtream_candidate(u)
                    .map(|a| CredentialMask { username: Some(a.username), password: Some(a.password) })
                    .unwrap_or_default(),
                SourceSpec::Xtream { account, .. } => CredentialMask { username: Some(account.username.clone()), password: Some(account.password.clone()) },
                SourceSpec::M3u { .. } | SourceSpec::Stalker { .. } => CredentialMask::default(),
            };
            if locator.get("masked").and_then(Value::as_bool).unwrap_or(false) && mask.password.is_none() {
                return Err(AppError::Unauthorized("the source's credentials are missing; edit the source and enter them again".into()));
            }
            req.url = mask.unmask(stored);
            // Session values a portal link carries (see `stalker::create_link`).
            if let Some(Value::Array(s)) = locator.get("scrub") {
                req.scrub.extend(s.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            if let Some(p) = mask.password.clone() {
                req.scrub.push(p);
            }
            // Per-entry options from the playlist win over the source profile.
            if let Some(ua) = locator.get("userAgent").and_then(Value::as_str) {
                req.user_agent = ua.to_owned();
            }
            if let Some(r) = locator.get("referrer").and_then(Value::as_str) {
                req.referrer = Some(r.to_owned());
            }
            if let Some(Value::Array(hs)) = locator.get("headers") {
                for h in hs {
                    if let (Some(k), Some(v)) = (h.get(0).and_then(Value::as_str), h.get(1).and_then(Value::as_str)) {
                        req.headers.retain(|(x, _)| !x.eq_ignore_ascii_case(k));
                        req.headers.push((k.to_owned(), v.to_owned()));
                    }
                }
            }
        }
        Some("xtream") => {
            let account = match spec {
                SourceSpec::Xtream { account, .. } => account.clone(),
                SourceSpec::M3u { origin: Origin::Url(u), .. } => {
                    detect::xtream_candidate(u).ok_or_else(|| AppError::InvalidInput("this item needs its Xtream account".into()))?
                }
                SourceSpec::M3u { .. } | SourceSpec::Stalker { .. } => return Err(AppError::InvalidInput("this item needs its Xtream account".into())),
            };
            let id = locator.get("id").and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput("stream id missing".into()))?;
            let kind = kind_of(locator).unwrap_or(kind);
            req.scrub.push(account.password.clone());
            match kind {
                ContentKind::Live => {
                    // MPEG-TS first (lowest latency, widest support), HLS as the alternate.
                    req.url = xtream::stream_url(&account, kind, id, "ts");
                    req.alternates.push(xtream::stream_url(&account, kind, id, "m3u8"));
                }
                _ => {
                    let ext = locator.get("ext").and_then(Value::as_str).filter(|e| !e.is_empty()).unwrap_or("mp4");
                    req.url = xtream::stream_url(&account, kind, id, ext);
                }
            }
        }
        _ => return Err(AppError::InvalidInput("unsupported stream locator".into())),
    }
    let local_playlist = matches!(spec, SourceSpec::M3u { origin: Origin::File(_), .. });
    for url in std::iter::once(&req.url).chain(&req.alternates) {
        check_locator(url, local_playlist)?;
    }
    Ok(req)
}

/// Puts the first allowed form of a live Xtream stream first, from the live
/// output formats the account reports (`allowed_output_formats`). Without
/// this, an HLS-only account pays a refused MPEG-TS load, a diagnosis and a
/// retry before every channel starts. Forms the account does not list stay
/// as fallbacks: some servers report less than they serve.
pub fn prefer_allowed_forms(req: &mut StreamRequest, allowed: &[String]) {
    if !req.live || allowed.is_empty() {
        return;
    }
    let ext = |url: &str| url.split(['?', '#']).next().unwrap_or("").rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let is_allowed = |url: &str| allowed.iter().any(|f| f.eq_ignore_ascii_case(&ext(url)));
    if is_allowed(&req.url) {
        return;
    }
    if let Some(i) = req.alternates.iter().position(|a| is_allowed(a)) {
        std::mem::swap(&mut req.url, &mut req.alternates[i]);
    }
}

/// Network protocols a stream may use, whatever the source.
const NETWORK_SCHEMES: &[&str] = &["http", "https", "rtmp", "rtmps", "rtmpt", "rtmpe", "rtsp", "rtsps", "srt", "mms", "mmsh", "mmst", "udp", "rtp"];

/// Refuses addresses the media engine must not open for this source.
///
/// A playlist fetched from the internet (and any Xtream or portal account)
/// may only point at network streams: a local path, `file:` URL or `\\server`
/// share would let a remote playlist read local files or make Windows
/// authenticate to an attacker's SMB server. Engine-specific protocols
/// (`edl://`, `av://`, `lavf://`, …) are refused everywhere, since they can
/// reach local files indirectly. A playlist the user picked from disk may
/// also name local files.
pub(crate) fn check_locator(url: &str, local_playlist: bool) -> AppResult<()> {
    let url = url.trim();
    let scheme = url.split_once(':').map(|(s, _)| s).filter(|s| {
        // One letter before ':' is a Windows drive (C:\…), not a scheme.
        s.len() > 1 && s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    match scheme.map(str::to_ascii_lowercase) {
        Some(s) if NETWORK_SCHEMES.contains(&s.as_str()) => Ok(()),
        Some(s) if s == "file" && local_playlist => Ok(()),
        None if local_playlist && !url.is_empty() => Ok(()),
        Some(s) if s != "file" => Err(AppError::InvalidInput(format!("this stream uses an address type TUNR doesn't open ({s}:)"))),
        _ => Err(AppError::InvalidInput(
            "this stream points to a file or network share on a computer; only playlists opened from this computer may play local files".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::RequestProfile;
    use crate::sources::XtreamAccount;
    use serde_json::json;

    fn xtream() -> SourceSpec {
        SourceSpec::Xtream {
            account: XtreamAccount { base: reqwest::Url::parse("http://h:8080/").unwrap(), username: "al".into(), password: "pw/9".into() },
            profile: RequestProfile { user_agent: Some("UA/1".into()), referer: Some("http://ref/".into()), origin: None, headers: vec![("X-A".into(), "1".into())] },
            secret_headers: vec![("Authorization".into(), "Bearer tok123".into())],
        }
    }

    #[test]
    fn xtream_live_gets_ts_then_hls() {
        let r = resolve(&xtream(), &json!({"type": "xtream", "kind": "live", "id": "10", "ext": null}), ContentKind::Live, "News").unwrap();
        assert_eq!(r.url, "http://h:8080/live/al/pw%2F9/10.ts");
        assert_eq!(r.alternates, vec!["http://h:8080/live/al/pw%2F9/10.m3u8"]);
        assert_eq!(r.user_agent, "UA/1");
        assert_eq!(r.referrer.as_deref(), Some("http://ref/"));
        assert!(r.headers.contains(&("Authorization".into(), "Bearer tok123".into())));
        assert!(r.live);
        let msg = r.redact("failed to open http://h:8080/live/al/pw%2F9/10.ts with Bearer tok123");
        assert!(!msg.contains("pw%2F9") && !msg.contains("tok123"), "{msg}");
        assert!(!format!("{r:?}").contains("pw"), "Debug output must not leak");
    }

    #[test]
    fn live_xtream_forms_follow_the_account_formats() {
        let live = || resolve(&xtream(), &json!({"type": "xtream", "kind": "live", "id": "10"}), ContentKind::Live, "News").unwrap();
        let fmts = |f: &[&str]| f.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let mut hls_only = live();
        prefer_allowed_forms(&mut hls_only, &fmts(&["m3u8"]));
        assert_eq!(hls_only.url, "http://h:8080/live/al/pw%2F9/10.m3u8");
        assert_eq!(hls_only.alternates, vec!["http://h:8080/live/al/pw%2F9/10.ts"], "the refused form stays as a fallback");
        for f in [&[][..], &["ts", "m3u8"][..], &["TS"][..], &["rtmp"][..]] {
            let mut r = live();
            prefer_allowed_forms(&mut r, &fmts(f));
            assert!(r.url.ends_with("10.ts"), "{f:?}");
        }
        let mut movie = resolve(&xtream(), &json!({"type": "xtream", "kind": "movie", "id": "5", "ext": "mkv"}), ContentKind::Movie, "Film").unwrap();
        prefer_allowed_forms(&mut movie, &fmts(&["m3u8"]));
        assert!(movie.url.ends_with("5.mkv"), "VOD is not affected");
    }

    fn m3u(origin: Origin) -> SourceSpec {
        SourceSpec::M3u { origin, profile: RequestProfile::default(), secret_headers: vec![] }
    }

    #[test]
    fn remote_playlists_cannot_open_local_files_or_shares() {
        let remote = m3u(Origin::Url("http://h/list.m3u".into()));
        for url in [
            r"\\attacker\share\x.ts",
            "//attacker/share/x.ts",
            r"C:\Users\me\secret.mkv",
            "c:/Users/me/secret.mkv",
            "/etc/passwd",
            "file:///C:/Users/me/secret.mkv",
            "FILE://attacker/share/x.ts",
            "edl://%10%C:/x.mkv",
            "av://dshow:video=cam",
            "smb://attacker/share/x.ts",
            "",
        ] {
            let err = resolve(&remote, &json!({"type": "url", "url": url}), ContentKind::Movie, "x").unwrap_err();
            assert!(matches!(err, AppError::InvalidInput(_)), "{url} must be refused");
        }
        for url in ["http://h/a.ts", "HTTPS://h/a.m3u8", "rtmp://h/live/a", "rtsp://cam/1", "srt://h:9000", "udp://@239.0.0.1:1234", "rtp://239.0.0.1:5000"] {
            assert!(resolve(&remote, &json!({"type": "url", "url": url}), ContentKind::Live, "x").is_ok(), "{url} must play");
        }
    }

    #[test]
    fn local_playlists_may_open_local_files_but_not_engine_protocols() {
        let local = m3u(Origin::File(r"C:\lists\home.m3u".into()));
        for url in [r"C:\Videos\a.mkv", r"\\nas\media\a.mkv", "file:///C:/Videos/a.mkv", "/media/a.mkv", "http://h/a.ts"] {
            assert!(resolve(&local, &json!({"type": "url", "url": url}), ContentKind::Movie, "x").is_ok(), "{url} must play");
        }
        for url in ["edl://C:/a.mkv", "lavf://file:C:/a.mkv"] {
            assert!(resolve(&local, &json!({"type": "url", "url": url}), ContentKind::Movie, "x").is_err(), "{url} must be refused");
        }
    }

    #[test]
    fn masked_urls_are_completed_and_entry_options_win() {
        let spec = SourceSpec::M3u {
            origin: Origin::Url("http://h/get.php?username=al&password=s3cr3t".into()),
            profile: RequestProfile::default(),
            secret_headers: vec![],
        };
        let loc = json!({"type": "url", "url": "http://h/movie/{tunr:username}/{tunr:password}/5.mkv", "masked": true, "userAgent": "VLC/3", "headers": [["Origin", "http://o"]]});
        let r = resolve(&spec, &loc, ContentKind::Movie, "Film").unwrap();
        assert_eq!(r.url, "http://h/movie/al/s3cr3t/5.mkv");
        assert_eq!(r.user_agent, "VLC/3");
        assert!(r.headers.contains(&("Origin".into(), "http://o".into())));
        assert!(!r.live);
        // Masked URL without the credentials to fill it.
        let plain = SourceSpec::M3u { origin: Origin::Url("http://h/list.m3u".into()), profile: RequestProfile::default(), secret_headers: vec![] };
        assert!(matches!(resolve(&plain, &loc, ContentKind::Movie, "Film"), Err(AppError::Unauthorized(_))));
    }
}
