//! Xtream Codes API client.
//!
//! * Every call goes through [`crate::net::send`] (profile headers, bounded
//!   retries, classified failures). URLs carry the password in the query, so
//!   they are only ever logged redacted.
//! * Large lists (`get_live_streams`, `get_vod_streams`, `get_series`) are
//!   decoded element by element from a bounded pipe: a 300 MB response never
//!   sits in memory as one document.
//! * Lists may arrive as arrays or index-keyed objects; fields arrive as
//!   numbers, numeric strings, empty strings or null ([`super::json`]).
//! * Catalog rows store `{"type":"xtream","kind","id","ext"}`; the stream URL
//!   with credentials is built only at play time ([`stream_url`]).

use std::fmt;

use reqwest::{Client, Url};
use serde::de::{self, Deserializer as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use super::json as j;
use super::{pipe, XtreamAccount};
use crate::catalog::{CategoryIn, ChannelIn, ClassSource, ContentKind, EpisodeIn, MovieIn, SeriesIn};
use crate::error::{AppError, AppResult};
use crate::net::{self, RequestProfile};

/// Endpoint names that may be pasted as part of a server address.
const ENDPOINTS: &[&str] = &["player_api.php", "get.php", "panel_api.php", "xmltv.php"];

/// Server root for an address: query dropped, known endpoint removed, ends in '/'.
pub fn server_root(url: &Url) -> Url {
    let mut root = url.clone();
    root.set_query(None);
    root.set_fragment(None);
    let path = root.path().to_owned();
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.last().is_some_and(|s| ENDPOINTS.iter().any(|e| s.eq_ignore_ascii_case(e))) {
        segments.pop();
    }
    let joined = segments.join("/");
    root.set_path(&if joined.is_empty() { "/".to_owned() } else { format!("/{joined}/") });
    root
}

impl XtreamAccount {
    /// `player_api.php` URL with properly encoded parameters.
    pub fn api_url(&self, action: Option<&str>, extra: &[(&str, &str)]) -> String {
        let mut url = self.base.join("player_api.php").unwrap_or_else(|_| self.base.clone());
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("username", &self.username).append_pair("password", &self.password);
            if let Some(a) = action {
                q.append_pair("action", a);
            }
            for (k, v) in extra {
                q.append_pair(k, v);
            }
        }
        url.into()
    }

    /// The account's M3U export (`get.php`), used when the API is unusable.
    pub fn m3u_url(&self) -> String {
        let mut url = self.base.join("get.php").unwrap_or_else(|_| self.base.clone());
        url.query_pairs_mut()
            .append_pair("username", &self.username)
            .append_pair("password", &self.password)
            .append_pair("type", "m3u_plus")
            .append_pair("output", "ts");
        url.into()
    }
}

/// Playable URL for a stored Xtream locator. User name and password are
/// percent-encoded as path segments.
pub fn stream_url(account: &XtreamAccount, kind: ContentKind, id: &str, ext: &str) -> String {
    let mut url = account.base.clone();
    let prefix = match kind {
        ContentKind::Live => "live",
        ContentKind::Movie => "movie",
        ContentKind::Series => "series",
    };
    if let Ok(mut segs) = url.path_segments_mut() {
        segs.pop_if_empty().push(prefix).push(&account.username).push(&account.password).push(&format!("{id}.{ext}"));
    }
    url.into()
}

/* ---------------------------------------------------------------- account */

#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AccountStatus {
    pub status: String,
    /// Unix ms.
    #[ts(type = "number | null")]
    pub expires_at: Option<i64>,
    pub max_connections: Option<u32>,
    pub active_connections: Option<u32>,
    pub is_trial: bool,
    /// Live output formats the server allows ("m3u8", "ts", "rtmp").
    pub formats: Vec<String>,
    pub server_timezone: Option<String>,
}

/// Interprets a `player_api.php` response. `Ok(None)` means "this is not an
/// Xtream API" (not JSON, or no `user_info`), as opposed to rejected credentials.
pub fn read_account(body: &[u8]) -> AppResult<Option<AccountStatus>> {
    let Ok(v) = net::parse_json(body) else { return Ok(None) };
    let Some(user) = v.get("user_info").filter(|u| u.is_object()) else {
        return Ok(None);
    };
    if !j::flag(user, "auth") {
        return Err(AppError::Unauthorized("the server rejected the user name or password".into()));
    }
    let status = j::text(user, "status").unwrap_or_else(|| "Active".into());
    if !status.eq_ignore_ascii_case("active") {
        return Err(AppError::Unauthorized(format!("the account is not active ({status})")));
    }
    let server = v.get("server_info").cloned().unwrap_or(Value::Null);
    Ok(Some(AccountStatus {
        status,
        expires_at: j::int(user, "exp_date").filter(|t| *t > 0).map(|t| t * 1000),
        max_connections: j::int(user, "max_connections").map(|n| n.max(0) as u32),
        active_connections: j::int(user, "active_cons").map(|n| n.max(0) as u32),
        is_trial: j::flag(user, "is_trial"),
        formats: user.get("allowed_output_formats").map(|f| j::items(f).iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
        server_timezone: j::text(&server, "timezone"),
    }))
}

pub async fn probe(
    client: &Client,
    account: &XtreamAccount,
    profile: &RequestProfile,
    secret_headers: &[(String, String)],
    cancel: &CancellationToken,
) -> AppResult<Option<AccountStatus>> {
    let body = net::get_bytes(client, &account.api_url(None, &[]), profile, secret_headers, cancel, 4 * 1024 * 1024).await?;
    read_account(&body)
}

/// Small JSON call (categories, info endpoints).
pub async fn call(
    client: &Client,
    account: &XtreamAccount,
    profile: &RequestProfile,
    secret_headers: &[(String, String)],
    cancel: &CancellationToken,
    action: &str,
    extra: &[(&str, &str)],
) -> AppResult<Value> {
    let body = net::get_bytes(client, &account.api_url(Some(action), extra), profile, secret_headers, cancel, net::JSON_LIMIT).await?;
    let v = net::parse_json(&body)?;
    reject_auth_error(&v)?;
    Ok(v)
}

fn reject_auth_error(v: &Value) -> AppResult<()> {
    if v.get("user_info").is_some_and(|u| !j::flag(u, "auth")) {
        return Err(AppError::Unauthorized("the server rejected the user name or password".into()));
    }
    Ok(())
}

/* ------------------------------------------------------- streamed arrays */

struct Items<'a, F> {
    on_item: &'a mut F,
    count: &'a mut u64,
    failure: &'a mut Option<AppError>,
}

impl<'de, F: FnMut(Value) -> AppResult<()>> Visitor<'de> for Items<'_, F> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON list")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(v) = seq.next_element::<Value>()? {
            *self.count += 1;
            if let Err(e) = (self.on_item)(v) {
                *self.failure = Some(e);
                return Err(de::Error::custom("stopped"));
            }
        }
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            let v: Value = map.next_value()?;
            if key == "user_info" && !j::flag(&v, "auth") {
                *self.failure = Some(AppError::Unauthorized("the server rejected the user name or password".into()));
                return Err(de::Error::custom("stopped"));
            }
            if !v.is_object() {
                continue; // e.g. {"error": "..."}
            }
            *self.count += 1;
            if let Err(e) = (self.on_item)(v) {
                *self.failure = Some(e);
                return Err(de::Error::custom("stopped"));
            }
        }
        Ok(())
    }

    // Servers answer "no items" as null, false, "" or [].
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_none<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
}

/// Decodes a JSON list from any reader, calling `on_item` per element.
pub fn read_items(reader: impl std::io::Read, mut on_item: impl FnMut(Value) -> AppResult<()>) -> AppResult<u64> {
    let mut count = 0;
    let mut failure = None;
    let mut de = serde_json::Deserializer::from_reader(std::io::BufReader::with_capacity(256 * 1024, reader));
    let result = (&mut de).deserialize_any(Items { on_item: &mut on_item, count: &mut count, failure: &mut failure });
    if let Some(e) = failure {
        return Err(e);
    }
    match result {
        Ok(()) => Ok(count),
        Err(e) if e.is_eof() && count == 0 => Ok(0), // empty body
        Err(e) if e.is_eof() => Err(AppError::Provider("the list ended early (connection dropped?)".into())),
        Err(_) => Err(AppError::Provider("the server did not return a valid JSON list".into())),
    }
}

/// Downloads `action` and hands each element to `on_item` on a blocking
/// thread, with at most [`pipe::PIPE_CHUNKS`] chunks in flight.
#[allow(clippy::too_many_arguments)]
pub async fn stream_items<F>(
    client: &Client,
    account: &XtreamAccount,
    profile: &RequestProfile,
    secret_headers: &[(String, String)],
    cancel: &CancellationToken,
    action: &str,
    progress: &(dyn Fn(u64) + Send + Sync),
    on_item: F,
) -> AppResult<u64>
where
    F: FnMut(Value) -> AppResult<()> + Send + 'static,
{
    stream_items_hashed(client, account, profile, secret_headers, cancel, action, progress, on_item, None).await
}

/// [`stream_items`], fingerprinting the list into `fp`.
#[allow(clippy::too_many_arguments)]
pub async fn stream_items_hashed<F>(
    client: &Client,
    account: &XtreamAccount,
    profile: &RequestProfile,
    secret_headers: &[(String, String)],
    cancel: &CancellationToken,
    action: &str,
    progress: &(dyn Fn(u64) + Send + Sync),
    on_item: F,
    fp: Option<&mut pipe::Fingerprint>,
) -> AppResult<u64>
where
    F: FnMut(Value) -> AppResult<()> + Send + 'static,
{
    let resp = net::send(client, &account.api_url(Some(action), &[]), profile, secret_headers, cancel).await?;
    let (tx, reader) = pipe::channel(pipe::PIPE_CHUNKS);
    let parser = tokio::task::spawn_blocking(move || read_items(reader, on_item));
    // Decoded element by element, so a large list costs no extra memory: cap like a playlist.
    let pumped = pipe::pump_response_hashed(resp, tx, net::PLAYLIST_LIMIT, cancel, progress, fp).await;
    let parsed = parser.await.map_err(|e| AppError::Internal(format!("parser task failed: {e}")))?;
    match (pumped, parsed) {
        (Err(e), _) => Err(e),
        (Ok(_), r) => r,
    }
}

/// Downloads `action`'s list to a temporary file (see [`pipe::spool_response`]).
pub async fn spool_items(
    client: &Client,
    account: &XtreamAccount,
    profile: &RequestProfile,
    secret_headers: &[(String, String)],
    cancel: &CancellationToken,
    action: &str,
    progress: &(dyn Fn(u64) + Send + Sync),
) -> AppResult<pipe::Spooled> {
    let resp = net::send(client, &account.api_url(Some(action), &[]), profile, secret_headers, cancel).await?;
    pipe::spool_response(resp, net::PLAYLIST_LIMIT, cancel, progress).await
}

/// Reads a spooled list element by element on a blocking thread.
pub async fn read_items_file<F>(path: std::path::PathBuf, on_item: F) -> AppResult<u64>
where
    F: FnMut(Value) -> AppResult<()> + Send + 'static,
{
    tokio::task::spawn_blocking(move || read_items(std::fs::File::open(&path)?, on_item))
        .await
        .map_err(|e| AppError::Internal(format!("parser task failed: {e}")))?
}

/* ----------------------------------------------------------------- mapping */

pub fn category(v: &Value, kind: ContentKind) -> Option<CategoryIn> {
    Some(CategoryIn { kind, source_id: j::text(v, "category_id")?, name: j::text(v, "category_name").unwrap_or_else(|| "Untitled".into()) })
}

fn locator(kind: ContentKind, id: &str, ext: Option<String>) -> Value {
    json!({ "type": "xtream", "kind": kind.as_str(), "id": id, "ext": ext })
}

/// The part of an item's API record worth storing: only what is read back later
/// (`raw` is otherwise never consulted, and the full records of a large account
/// add up to ~70 MB written, JSON-validated and synced per import).
/// Movies and series keep their TMDB id (metadata matching); channels need nothing:
/// catch-up for API channels follows from the locator and `catchup_days`.
fn kept(v: &Value, keys: &[&str]) -> Value {
    let mut out = serde_json::Map::new();
    for k in keys {
        if let Some(x) = v.get(*k).filter(|x| !x.is_null() && x.as_str() != Some("")) {
            out.insert((*k).to_owned(), x.clone());
        }
    }
    Value::Object(out)
}

const KEPT_VOD: &[&str] = &["tmdb", "tmdb_id"];

pub fn live(v: Value) -> Option<ChannelIn> {
    let id = j::text(&v, "stream_id")?;
    let name = j::text(&v, "name").unwrap_or_else(|| format!("Channel {id}"));
    Some(ChannelIn {
        number: j::int(&v, "num"),
        category: j::text(&v, "category_id"),
        logo: j::text(&v, "stream_icon"),
        epg_id: j::text(&v, "epg_channel_id"),
        catchup_days: if j::flag(&v, "tv_archive") { j::int(&v, "tv_archive_duration").unwrap_or(0) } else { 0 },
        locator: locator(ContentKind::Live, &id, None),
        source_id: id,
        name,
        raw: kept(&v, &[]),
        class_source: ClassSource::Provider,
    })
}

pub fn vod(v: Value) -> Option<MovieIn> {
    let id = j::text(&v, "stream_id")?;
    let name = j::text(&v, "name").or_else(|| j::text(&v, "title")).unwrap_or_else(|| format!("Movie {id}"));
    // The full name is kept, as for M3U: the writer reads the quality and
    // language that follow the year ("(1995) MULTI 4K").
    let (_, title_year) = crate::ids::split_year(&name);
    Some(MovieIn {
        title: name.trim().to_owned(),
        year: j::year(&v, &["year", "releaseDate", "releasedate"], None).or(title_year),
        category: j::text(&v, "category_id"),
        poster: j::text(&v, "stream_icon"),
        rating: j::rating(&v),
        added_at: j::int(&v, "added"),
        container: j::text(&v, "container_extension"),
        locator: locator(ContentKind::Movie, &id, j::text(&v, "container_extension")),
        source_id: id,
        raw: kept(&v, KEPT_VOD),
        class_source: ClassSource::Provider,
        ..MovieIn::default()
    })
}

pub fn series(v: Value) -> Option<SeriesIn> {
    let id = j::text(&v, "series_id")?;
    let name = j::text(&v, "name").or_else(|| j::text(&v, "title")).unwrap_or_else(|| format!("Series {id}"));
    // The full name is kept, as for M3U: the writer reads the quality and
    // language that follow the year ("(1995) MULTI 4K").
    let (_, title_year) = crate::ids::split_year(&name);
    Some(SeriesIn {
        title: name.trim().to_owned(),
        year: j::year(&v, &["year", "releaseDate", "release_date"], None).or(title_year),
        category: j::text(&v, "category_id"),
        poster: j::text(&v, "cover"),
        overview: j::text(&v, "plot"),
        rating: j::rating(&v),
        added_at: j::int(&v, "last_modified"),
        source_id: id,
        raw: kept(&v, KEPT_VOD),
        class_source: ClassSource::Provider,
    })
}

/// Episodes from a `get_series_info` response.
pub fn episodes(series_source_id: &str, info: &Value) -> Vec<EpisodeIn> {
    let mut out = Vec::new();
    let Some(seasons) = info.get("episodes") else { return out };
    let lists: Vec<(Option<i32>, &Value)> = match seasons {
        Value::Object(map) => map.iter().map(|(k, v)| (k.trim().parse().ok(), v)).collect(),
        Value::Array(a) => a.iter().map(|v| (None, v)).collect(),
        _ => Vec::new(),
    };
    for (season_key, list) in lists {
        for ep in j::items(list) {
            let Some(id) = j::text(ep, "id") else { continue };
            let meta = ep.get("info").cloned().unwrap_or(Value::Null);
            let season = j::int(ep, "season").map(|s| s as i32).or(season_key).unwrap_or(1);
            let ext = j::text(ep, "container_extension");
            out.push(EpisodeIn {
                series_source_id: series_source_id.to_owned(),
                season,
                number: j::int(ep, "episode_num").unwrap_or(0) as i32,
                title: j::text(ep, "title").unwrap_or_else(|| format!("Episode {id}")),
                overview: j::text(&meta, "plot"),
                air_date: j::text_any(&meta, &["releasedate", "release_date", "air_date"]),
                runtime_min: j::duration_minutes(&meta),
                still: j::text_any(&meta, &["movie_image", "cover_big"]),
                container: ext.clone(),
                locator: locator(ContentKind::Series, &id, ext),
                source_id: id,
                raw: ep.clone(),
                class_source: ClassSource::Provider,
            });
        }
    }
    out
}

/// Details from `get_vod_info`, applied to an existing movie on demand.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct VodInfo {
    pub overview: Option<String>,
    pub runtime_min: Option<i32>,
    pub rating: Option<f64>,
    pub year: Option<i32>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub genre: Option<String>,
    pub cast: Option<String>,
    pub director: Option<String>,
    pub container: Option<String>,
}

/// First usable backdrop: providers send a list of URLs or a single one.
fn backdrop(info: &Value) -> Option<String> {
    let usable = |s: &str| {
        let s = s.trim();
        (s.starts_with("http://") || s.starts_with("https://")).then(|| s.to_owned())
    };
    match info.get("backdrop_path") {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).find_map(usable),
        Some(Value::String(s)) => usable(s),
        _ => None,
    }
}

/// A free-text credit list ("A, B, C"), trimmed; placeholders count as missing.
fn credits(v: &Value, keys: &[&str]) -> Option<String> {
    let s = j::text_any(v, keys)?;
    let s = s.trim().trim_matches(',').trim();
    let placeholder = matches!(s.to_ascii_lowercase().as_str(), "" | "n/a" | "na" | "none" | "unknown" | "-");
    (!placeholder).then(|| s.to_owned())
}

pub fn vod_info(v: &Value) -> VodInfo {
    let info = v.get("info").cloned().unwrap_or(Value::Null);
    let data = v.get("movie_data").cloned().unwrap_or(Value::Null);
    VodInfo {
        overview: j::text_any(&info, &["plot", "description"]),
        runtime_min: j::duration_minutes(&info),
        rating: j::rating(&info),
        year: j::year(&info, &["releasedate", "release_date", "year"], None),
        poster: j::text_any(&info, &["movie_image", "cover_big"]),
        backdrop: backdrop(&info),
        genre: credits(&info, &["genre"]),
        cast: credits(&info, &["cast", "actors"]),
        director: credits(&info, &["director"]),
        container: j::text(&data, "container_extension"),
    }
}

/// Series details from the `info` block of a `get_series_info` response.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeriesInfo {
    pub overview: Option<String>,
    pub rating: Option<f64>,
    pub year: Option<i32>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub genre: Option<String>,
    pub cast: Option<String>,
    pub director: Option<String>,
}

pub fn series_info(v: &Value) -> SeriesInfo {
    let info = v.get("info").cloned().unwrap_or(Value::Null);
    SeriesInfo {
        overview: j::text_any(&info, &["plot", "description"]),
        rating: j::rating(&info),
        year: j::year(&info, &["releaseDate", "release_date", "releasedate", "year"], None),
        poster: j::text_any(&info, &["cover", "cover_big"]),
        backdrop: backdrop(&info),
        genre: credits(&info, &["genre"]),
        cast: credits(&info, &["cast", "actors"]),
        director: credits(&info, &["director"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Reply, TestServer};

    #[test]
    fn stores_only_the_record_fields_read_back() {
        let ch = live(json!({"stream_id": 7, "name": "News", "stream_icon": "http://i/7.png", "tv_archive": 1, "tv_archive_duration": 3})).unwrap();
        assert_eq!(ch.raw, json!({}));
        assert_eq!(ch.catchup_days, 3);
        let m = vod(json!({"stream_id": 8, "name": "Heat (1995)", "tmdb": "949", "rating": "8", "plot": "long text"})).unwrap();
        assert_eq!(m.raw, json!({"tmdb": "949"}));
        let s = series(json!({"series_id": 9, "name": "Show", "tmdb_id": 1399, "tmdb": "", "cast": "a, b"})).unwrap();
        assert_eq!(s.raw, json!({"tmdb_id": 1399}));
    }

    fn account(base: &str) -> XtreamAccount {
        XtreamAccount { base: server_root(&Url::parse(base).unwrap()), username: "al ice".into(), password: "p&ss/1".into() }
    }

    #[test]
    fn roots_and_urls_are_encoded() {
        let a = account("http://h.example:8080/sub/player_api.php?x=1");
        assert_eq!(a.base.as_str(), "http://h.example:8080/sub/");
        assert_eq!(a.api_url(Some("get_live_streams"), &[]), "http://h.example:8080/sub/player_api.php?username=al+ice&password=p%26ss%2F1&action=get_live_streams");
        assert_eq!(stream_url(&a, ContentKind::Movie, "77", "mkv"), "http://h.example:8080/sub/movie/al%20ice/p&ss%2F1/77.mkv");
        assert_eq!(server_root(&Url::parse("http://h/").unwrap()).as_str(), "http://h/");
    }

    #[test]
    fn account_responses() {
        let ok = br#"{"user_info":{"auth":1,"status":"Active","exp_date":"1767225600","max_connections":"2","active_cons":0,"allowed_output_formats":["m3u8","ts"]},"server_info":{"timezone":"UTC"}}"#;
        let s = read_account(ok).unwrap().unwrap();
        assert_eq!(s.expires_at, Some(1_767_225_600_000));
        assert_eq!(s.max_connections, Some(2));
        assert_eq!(s.formats, vec!["m3u8", "ts"]);
        assert!(matches!(read_account(br#"{"user_info":{"auth":0}}"#), Err(AppError::Unauthorized(_))));
        assert!(matches!(read_account(br#"{"user_info":{"auth":1,"status":"Expired"}}"#), Err(AppError::Unauthorized(_))));
        assert_eq!(read_account(b"#EXTM3U\n").unwrap(), None);
        assert_eq!(read_account(b"<html>nope</html>").unwrap(), None);
    }

    #[test]
    fn lists_in_every_shape() {
        let mut seen = Vec::new();
        let n = read_items(&br#"[{"stream_id":1},{"stream_id":"2"}]"#[..], |v| {
            seen.push(v);
            Ok(())
        })
        .unwrap();
        assert_eq!(n, 2);
        assert_eq!(read_items(&br#"{"0":{"stream_id":1},"1":{"stream_id":2}}"#[..], |_| Ok(())).unwrap(), 2);
        for empty in [&b""[..], b"null", b"[]", b"false", b"\"\""] {
            assert_eq!(read_items(empty, |_| Ok(())).unwrap(), 0);
        }
        assert!(matches!(read_items(&br#"{"user_info":{"auth":0}}"#[..], |_| Ok(())), Err(AppError::Unauthorized(_))));
        assert!(matches!(read_items(&br#"[{"stream_id":1},{"stre"#[..], |_| Ok(())), Err(AppError::Provider(_))));
        assert!(matches!(read_items(&b"<html>"[..], |_| Ok(())), Err(AppError::Provider(_))));
    }

    #[test]
    fn maps_records_leniently() {
        let c = live(json!({"num": "4", "name": "News", "stream_id": 10, "stream_icon": "", "epg_channel_id": "news.uk", "category_id": "3", "tv_archive": 1, "tv_archive_duration": "7"})).unwrap();
        assert_eq!((c.source_id.as_str(), c.number, c.catchup_days, c.logo.as_deref()), ("10", Some(4), 7, None));
        assert_eq!(c.locator, json!({"type": "xtream", "kind": "live", "id": "10", "ext": null}));
        let m = vod(json!({"stream_id": "5", "name": "Heat (1995)", "rating_5based": 4, "container_extension": "mkv", "added": "1700000000"})).unwrap();
        assert_eq!((m.title.as_str(), m.year, m.rating, m.added_at), ("Heat (1995)", Some(1995), Some(8.0), Some(1_700_000_000)));
        // What follows the year is the version's quality and language: the writer reads it.
        let m = vod(json!({"stream_id": "6", "name": "EN - Heat (1995) 4K", "container_extension": "mkv"})).unwrap();
        assert_eq!((m.title.as_str(), m.year), ("EN - Heat (1995) 4K", Some(1995)));
        let s = series(json!({"series_id": "7", "name": "Dark (2017) GERMAN"})).unwrap();
        assert_eq!((s.title.as_str(), s.year), ("Dark (2017) GERMAN", Some(2017)));
        assert!(live(json!({"name": "no id"})).is_none());
        let eps = episodes("9", &json!({"episodes": {"1": [{"id": "100", "episode_num": 1, "title": "Pilot", "container_extension": "mp4", "info": {"duration_secs": 2700}}], "2": {"0": {"id": "200", "episode_num": "3"}}}}));
        assert_eq!(eps.len(), 2);
        assert_eq!((eps[0].season, eps[0].number, eps[0].runtime_min), (1, 1, Some(45)));
        assert_eq!((eps[1].season, eps[1].number), (2, 3));
        let info = vod_info(&json!({"info": {"plot": "A heist.", "duration": "01:50:00", "backdrop_path": ["http://i/b.jpg"]}, "movie_data": {"container_extension": "mkv"}}));
        assert_eq!((info.runtime_min, info.backdrop.as_deref()), (Some(110), Some("http://i/b.jpg")));
    }

    #[tokio::test]
    async fn streams_a_large_list_through_a_bounded_pipe() {
        let mut body = String::from("[");
        for i in 0..50_000 {
            if i > 0 {
                body.push(',');
            }
            body.push_str(&format!(r#"{{"stream_id":{i},"name":"Channel {i}","category_id":"1"}}"#));
        }
        body.push(']');
        let server = TestServer::start(move |_| Reply::text(200, &body).chunked()).await;
        let a = account(&server.base());
        let client = net::build_client().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let n = stream_items(&client, &a, &RequestProfile::default(), &[], &CancellationToken::new(), "get_live_streams", &|_| {}, move |v| {
            tx.send(live(v).is_some()).map_err(|_| AppError::Cancelled)
        })
        .await
        .unwrap();
        assert_eq!(n, 50_000);
        let mut ok = 0;
        while let Ok(x) = rx.try_recv() {
            ok += usize::from(x);
        }
        assert_eq!(ok, 50_000);
        let req = server.request("/player_api.php").unwrap();
        assert_eq!(req.query_param("action").as_deref(), Some("get_live_streams"));
    }

    #[tokio::test]
    async fn dropped_connection_mid_list_is_an_error() {
        let body = format!("[{}]", (0..5000).map(|i| format!(r#"{{"stream_id":{i}}}"#)).collect::<Vec<_>>().join(","));
        let server = TestServer::start(move |_| Reply::text(200, &body).cut_after(20_000)).await;
        let a = account(&server.base());
        let client = net::build_client().unwrap();
        let r = stream_items(&client, &a, &RequestProfile::default(), &[], &CancellationToken::new(), "get_vod_streams", &|_| {}, |_| Ok(())).await;
        assert!(r.is_err(), "{r:?}");
    }
}
