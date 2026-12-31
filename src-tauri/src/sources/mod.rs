//! Source engine: turns M3U playlists, Xtream accounts and Stalker portals into catalog
//! batches, and turns stored locators back into playable requests.
//!
//! * [`m3u`]: streaming, chunk-fed M3U / M3U Plus parser.
//! * [`xtream`]: Xtream Codes API client with streamed JSON arrays.
//! * [`stalker`]: Stalker / MAG portal client (MAC handshake, paged lists).
//! * [`detect`]: decides how to read a source (verified Xtream API, or M3U).
//! * [`import`]: the bounded download → parse → write pipeline.
//! * [`pipe`]: byte-chunk channel that feeds blocking parsers.
//!
//! Credentials never reach catalog rows or logs: Xtream items store ids and
//! M3U URLs have the account's user/password masked (see
//! [`m3u::CredentialMask`]); the real values come from the OS vault at play time.

pub mod detect;
pub mod groups;
pub mod guide;
pub mod import;
#[cfg(test)]
mod import_tests;
pub mod json;
pub mod m3u;
pub mod pipe;
pub mod service;
pub mod stalker;
pub mod xtream;
pub mod xmltv;

use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::catalog::{ClassSource, ContentKind};
use crate::connections::ProviderKind;
use crate::error::{AppError, AppResult};
use crate::net::RequestProfile;

/// Stable short id from arbitrary text (FNV-1a 64), for entries without ids.
pub fn stable_id(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Adds a scheme when missing and checks the address is http(s).
pub fn normalize_base_url(input: &str) -> AppResult<Url> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("server address is required".into()));
    }
    let with_scheme = if trimmed.contains("://") { trimmed.to_owned() } else { format!("http://{trimmed}") };
    let url = Url::parse(&with_scheme).map_err(|_| AppError::InvalidInput("server address is not a valid URL".into()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(AppError::InvalidInput("server address must be an http(s) URL".into()));
    }
    Ok(url)
}

/* --------------------------------------------------------- classification */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Classified {
    pub kind: ContentKind,
    pub source: ClassSource,
}

const VOD_EXT: &[&str] = &["mp4", "mkv", "avi", "mov", "m4v", "wmv", "mpg", "mpeg", "webm", "flv", "divx", "ogv"];

static SERIES_GROUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(series|s[ée]ries|serien|serie|tv shows?|shows|seasons?|saisons?)\b").expect("regex"));
static MOVIE_GROUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(vod|movies?|films?|filmes|pel[ií]culas|cinema|kino)\b").expect("regex"));

/// Classifies an M3U entry.
///
/// 1. Confirmed by URL layout (`/movie/`, `/series/`, `/live/` path segments
///    used by panel-generated playlists).
/// 2. Inferred from metadata: an episode marker (S01E02, 1x02) together with a
///    VOD container or series-like group; a VOD container extension
///    (.mkv/.mp4…) or a positive duration together with a movie-like group.
/// 3. Otherwise live (`Default`): a live stream that is mistaken for a movie is
///    worse than a movie listed with channels, so inference stays conservative.
pub fn classify(e: &m3u::Entry) -> Classified {
    let path = e.url.split(['?', '#']).next().unwrap_or(&e.url).to_ascii_lowercase();
    let has_seg = |s: &str| path.contains(&format!("/{s}/"));
    if has_seg("movie") || has_seg("movies") {
        return Classified { kind: ContentKind::Movie, source: ClassSource::Url };
    }
    // "/vod/" only says "on demand": CDNs use it for episodes too.
    if has_seg("vod") {
        let kind = if episode_marker(&e.name).is_some() { ContentKind::Series } else { ContentKind::Movie };
        return Classified { kind, source: ClassSource::Url };
    }
    if has_seg("series") {
        return Classified { kind: ContentKind::Series, source: ClassSource::Url };
    }
    if has_seg("live") {
        return Classified { kind: ContentKind::Live, source: ClassSource::Url };
    }
    let ext = m3u::extension(&e.url);
    let vod_ext = ext.as_deref().is_some_and(|x| VOD_EXT.contains(&x));
    let group = e.group().unwrap_or("");
    let has_duration = e.duration.is_some_and(|d| d > 0.0);
    if episode_marker(&e.name).is_some() && (vod_ext || has_duration || SERIES_GROUP.is_match(group)) {
        return Classified { kind: ContentKind::Series, source: ClassSource::Metadata };
    }
    if vod_ext || (has_duration && MOVIE_GROUP.is_match(group)) {
        return Classified { kind: ContentKind::Movie, source: ClassSource::Metadata };
    }
    Classified { kind: ContentKind::Live, source: ClassSource::Default }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeMarker {
    pub series: String,
    pub season: i32,
    pub episode: i32,
}

static SXXEYY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(.*?)[\s._\-:|]*\bS(\d{1,3})[\s._-]{0,3}E(\d{1,4})\b").expect("regex"));
/// Spelled out, in the languages IPTV playlists use most:
/// "Season 1 Episode 2", "Saison 1 Épisode 2", "Temporada 1 Episodio 2", "Staffel 1 Folge 2"…
static SPELLED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(.*?)[\s._\-:|(\[]*\b(?:season|saison|temporada|staffel|stagione|seizoen|sezon|sezona|sezonul)[\s._]*(\d{1,3})[\s._\-:|,]*(?:episode|épisode|episodio|episódio|epizod|epizoda|folge|aflevering|odcinek|ep\.?)[\s._]*(\d{1,4})\b",
    )
    .expect("regex")
});
static NXNN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(.*?)[\s._\-:|]*\b(\d{1,2})x(\d{2,3})\b").expect("regex"));

/// "Show Name S01E02 …" or "Show Name 1x02" → series name, season, episode.
pub fn episode_marker(name: &str) -> Option<EpisodeMarker> {
    let c = SXXEYY.captures(name).or_else(|| SPELLED.captures(name)).or_else(|| NXNN.captures(name))?;
    Some(EpisodeMarker {
        series: c[1].trim_matches(|ch: char| ch.is_whitespace() || "-:|._".contains(ch)).to_owned(),
        season: c[2].parse().ok()?,
        episode: c[3].parse().ok()?,
    })
}

/* ---------------------------------------------------------------- specs */

/// Where an M3U playlist comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Origin {
    File(PathBuf),
    Url(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct XtreamAccount {
    /// Server root (scheme, host, port and any path prefix), ending in '/'.
    pub base: Url,
    pub username: String,
    pub password: String,
}

/// A configured source, with its secrets loaded from the vault.
#[derive(Debug, Clone)]
pub enum SourceSpec {
    M3u { origin: Origin, profile: RequestProfile, secret_headers: Vec<(String, String)> },
    Xtream { account: XtreamAccount, profile: RequestProfile, secret_headers: Vec<(String, String)> },
    /// `profile` already carries the set-top box identity (see [`stalker::profile_for`]).
    Stalker { account: stalker::StalkerAccount, profile: RequestProfile, secret_headers: Vec<(String, String)> },
}

/// Non-secret source settings stored in `providers.config`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct SourceConfig {
    /// M3U: a playlist URL without credentials, or a local file path.
    pub url: Option<String>,
    pub path: Option<String>,
    /// Xtream: server address and user name. Stalker: the portal address.
    pub server: Option<String>,
    pub username: Option<String>,
    pub profile: RequestProfile,
    /// Which parts of the catalog to import.
    pub sections: Sections,
}

/// Parts of a catalog to import. A skipped section is not downloaded when the
/// source lists it separately (Xtream, Stalker), and not stored otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct Sections {
    pub live: bool,
    pub movies: bool,
    pub series: bool,
}

impl Default for Sections {
    fn default() -> Self {
        Self { live: true, movies: true, series: true }
    }
}

/// Secret source settings stored in the vault.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SourceSecret {
    /// M3U URL that carries credentials (e.g. `get.php?username=…&password=…`).
    pub url: Option<String>,
    pub password: Option<String>,
    /// Stalker: the device MAC address the portal knows the account by.
    pub mac: Option<String>,
    /// Secret request headers (Authorization, Cookie…).
    pub headers: Vec<(String, String)>,
}

/// A playlist file's place. iOS moves the app's folder with every update, so
/// the copies kept in it are named from there.
fn local_file(path: &str) -> PathBuf {
    let path = PathBuf::from(path);
    match std::env::var_os("HOME") {
        Some(home) if cfg!(target_os = "ios") && path.is_relative() => PathBuf::from(home).join(path),
        _ => path,
    }
}

impl SourceSpec {
    pub fn from_provider(kind: ProviderKind, config: &Value, secret: Option<&Value>) -> AppResult<Self> {
        let config: SourceConfig =
            serde_json::from_value(config.clone()).map_err(|e| AppError::InvalidInput(format!("invalid source settings: {e}")))?;
        let secret: SourceSecret = match secret {
            Some(v) if !v.is_null() => {
                serde_json::from_value(v.clone()).map_err(|_| AppError::InvalidInput("invalid stored credentials".into()))?
            }
            _ => SourceSecret::default(),
        };
        let profile = config.profile.clone();
        match kind {
            ProviderKind::M3u => {
                let origin = if let Some(url) = secret.url.clone().or(config.url.clone()).filter(|u| !u.trim().is_empty()) {
                    let url = url.trim().to_owned();
                    if let Some(path) = url.strip_prefix("file:///") {
                        Origin::File(PathBuf::from(path))
                    } else {
                        let parsed = Url::parse(&url).map_err(|_| AppError::InvalidInput("playlist address is not a valid URL".into()))?;
                        if !matches!(parsed.scheme(), "http" | "https") {
                            return Err(AppError::InvalidInput("playlist address must be http(s) or a local file".into()));
                        }
                        Origin::Url(url)
                    }
                } else if let Some(path) = config.path.clone().filter(|p| !p.trim().is_empty()) {
                    Origin::File(local_file(path.trim()))
                } else {
                    return Err(AppError::InvalidInput("a playlist address or file is required".into()));
                };
                Ok(Self::M3u { origin, profile, secret_headers: secret.headers })
            }
            ProviderKind::Xtream => {
                let base = xtream::server_root(&normalize_base_url(config.server.as_deref().unwrap_or(""))?);
                let username = config.username.clone().filter(|u| !u.trim().is_empty()).ok_or_else(|| AppError::InvalidInput("user name is required".into()))?;
                let password = secret.password.clone().filter(|p| !p.is_empty()).ok_or_else(|| AppError::InvalidInput("password is required".into()))?;
                Ok(Self::Xtream { account: XtreamAccount { base, username: username.trim().to_owned(), password }, profile, secret_headers: secret.headers })
            }
            ProviderKind::Stalker => {
                let portal = normalize_base_url(config.server.as_deref().unwrap_or(""))?;
                let mac = secret.mac.as_deref().filter(|m| !m.trim().is_empty()).ok_or_else(|| AppError::InvalidInput("MAC address is required".into()))?;
                let account = stalker::StalkerAccount { portal, mac: stalker::normalize_mac(mac)? };
                let profile = stalker::profile_for(&account, &profile);
                Ok(Self::Stalker { account, profile, secret_headers: secret.headers })
            }
        }
    }

    pub fn profile(&self) -> &RequestProfile {
        match self {
            Self::M3u { profile, .. } | Self::Xtream { profile, .. } | Self::Stalker { profile, .. } => profile,
        }
    }

    pub fn secret_headers(&self) -> &[(String, String)] {
        match self {
            Self::M3u { secret_headers, .. } | Self::Xtream { secret_headers, .. } | Self::Stalker { secret_headers, .. } => secret_headers,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(name: &str, url: &str, group: Option<&str>, duration: f64) -> m3u::Entry {
        m3u::Entry {
            name: name.into(),
            url: url.into(),
            duration: Some(duration),
            attrs: group.map(|g| vec![("group-title".to_owned(), g.to_owned())]).unwrap_or_default(),
            ..m3u::Entry::default()
        }
    }

    #[test]
    fn classification_prefers_url_then_metadata_then_live() {
        let c = |e: &m3u::Entry| classify(e);
        assert_eq!(c(&entry("X", "http://h/movie/u/p/1.mkv", None, -1.0)), Classified { kind: ContentKind::Movie, source: ClassSource::Url });
        assert_eq!(c(&entry("X", "http://h/series/u/p/1.mkv", None, -1.0)).kind, ContentKind::Series);
        assert_eq!(c(&entry("Movies 24/7", "http://h/live/u/p/1.ts", Some("Movies"), -1.0)).source, ClassSource::Url);
        assert_eq!(c(&entry("Show S02E05", "http://h/a/1.mp4", None, -1.0)), Classified { kind: ContentKind::Series, source: ClassSource::Metadata });
        assert_eq!(c(&entry("Heat", "http://h/a/heat.mkv", None, -1.0)), Classified { kind: ContentKind::Movie, source: ClassSource::Metadata });
        // A live channel in a "Movies" group stays live without stronger evidence.
        assert_eq!(c(&entry("Movie Channel", "http://h/a/9.ts", Some("Movies"), -1.0)).kind, ContentKind::Live);
        assert_eq!(c(&entry("Movie Night", "http://h/a/9.ts", Some("VOD Movies"), 5400.0)).kind, ContentKind::Movie);
        assert_eq!(c(&entry("News", "http://h/a/news.m3u8", None, -1.0)), Classified { kind: ContentKind::Live, source: ClassSource::Default });
    }

    #[test]
    fn episode_markers_in_real_world_spellings() {
        for (name, series, season, episode) in [
            ("Breaking Bad S01E01", "Breaking Bad", 1, 1),
            ("Breaking Bad - S01 E01", "Breaking Bad", 1, 1),
            ("Breaking.Bad.S01.E01.720p", "Breaking.Bad", 1, 1),
            ("Dark S1 - E2", "Dark", 1, 2),
            ("EN | The Crown S04E10", "EN | The Crown", 4, 10),
            ("Friends 10x17", "Friends", 10, 17),
            ("The Wire Season 2 Episode 3", "The Wire", 2, 3),
            ("The Wire (Season 2, Episode 3)", "The Wire", 2, 3),
            ("Lupin Saison 1 Épisode 4", "Lupin", 1, 4),
            ("La Casa de Papel Temporada 3 Episodio 8", "La Casa de Papel", 3, 8),
            ("Dark Staffel 3 Folge 8", "Dark", 3, 8),
            ("Gomorra Stagione 2 Episodio 1", "Gomorra", 2, 1),
            ("Show Season 1 Ep. 5", "Show", 1, 5),
        ] {
            let m = episode_marker(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!((m.series.as_str(), m.season, m.episode), (series, season, episode), "{name}");
        }
        for name in ["Channel 4 HD", "Sport 1080p", "BBC One", "Euro 2024 Final", "Season Finale Special", "Movie 4K HDR", "UFC 300", "S4C", "E4 +1"] {
            assert!(episode_marker(name).is_none(), "{name}");
        }
    }

    #[test]
    fn vod_paths_hold_episodes_too() {
        let ep = entry("Dark S01E02", "http://cdn/vod/dark/s1e2.mp4", None, -1.0);
        assert_eq!(classify(&ep), Classified { kind: ContentKind::Series, source: ClassSource::Url });
        let film = entry("Heat (1995)", "http://cdn/vod/heat.mp4", None, -1.0);
        assert_eq!(classify(&film), Classified { kind: ContentKind::Movie, source: ClassSource::Url });
        // Xtream's own /movie/ path stays authoritative.
        let listed = entry("Dark S01E02", "http://h/movie/u/p/7.mp4", None, -1.0);
        assert_eq!(classify(&listed).kind, ContentKind::Movie);
    }

    #[test]
    fn episode_markers() {
        let m = episode_marker("The Office (US) S03E12 - Traveling Salesmen").unwrap();
        assert_eq!((m.series.as_str(), m.season, m.episode), ("The Office (US)", 3, 12));
        let m = episode_marker("Lost 2x05").unwrap();
        assert_eq!((m.series.as_str(), m.season, m.episode), ("Lost", 2, 5));
        assert!(episode_marker("Channel 4 HD").is_none());
        assert!(episode_marker("Sport 1080p").is_none());
    }

    #[test]
    fn specs_read_config_and_vault() {
        let spec = SourceSpec::from_provider(
            ProviderKind::Xtream,
            &json!({"server": "example.test:8080", "username": "alice"}),
            Some(&json!({"password": "pw"})),
        )
        .unwrap();
        match spec {
            SourceSpec::Xtream { account, .. } => {
                assert_eq!(account.base.as_str(), "http://example.test:8080/");
                assert_eq!(account.password, "pw");
            }
            _ => panic!("expected xtream"),
        }
        let spec = SourceSpec::from_provider(ProviderKind::M3u, &json!({}), Some(&json!({"url": "http://h/get.php?username=a&password=b"}))).unwrap();
        assert!(matches!(spec, SourceSpec::M3u { origin: Origin::Url(u), .. } if u.ends_with("password=b")));
        assert!(SourceSpec::from_provider(ProviderKind::M3u, &json!({}), None).is_err());
        let spec = SourceSpec::from_provider(ProviderKind::Stalker, &json!({"server": "portal.test/c/"}), Some(&json!({"mac": "00-1a-79-00-00-01"}))).unwrap();
        assert!(matches!(&spec, SourceSpec::Stalker { account, .. } if account.mac == "00:1A:79:00:00:01" && account.portal.as_str() == "http://portal.test/c/"));
        assert!(spec.profile().user_agent().contains("MAG200"), "portals get a set-top box identity");
        assert!(SourceSpec::from_provider(ProviderKind::Stalker, &json!({"server": "portal.test"}), None).is_err(), "the MAC is required");
        assert!(SourceSpec::from_provider(ProviderKind::Xtream, &json!({"server": "h", "username": "a"}), None).is_err());
    }
}
