//! Stalker / MAG portals (Ministra-style middleware).
//!
//! The portal identifies a set-top box by its MAC address: a handshake gives
//! a session token, and every later call carries the MAC (cookie) and the
//! token (`Authorization: Bearer`). Lists come from `load.php`/`portal.php`
//! JSON calls; live lists arrive whole, movies and series page by page.
//!
//! Streams are not stored as URLs: the catalog keeps the portal's `cmd`, and
//! a short-lived link is created with `create_link` when the item is played.
//!
//! The MAC and the token are credentials: they travel only as secret headers
//! (dropped by the HTTP client when a redirect leaves the portal's origin),
//! are never written to catalog rows, and are scrubbed from messages.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use reqwest::{Client, Url};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::json as j;
use crate::catalog::{CategoryIn, ChannelIn, ClassSource, ContentKind, EpisodeIn, MovieIn, SeriesIn};
use crate::error::{AppError, AppResult};
use crate::net::{self, RequestProfile};

/// What MAG set-top boxes send; portals often refuse other clients.
pub const MAG_USER_AGENT: &str =
    "Mozilla/5.0 (QtEmbedded; U; Linux; C) AppleWebKit/533.3 (KHTML, like Gecko) MAG200 stbapp ver: 2 rev: 250 Safari/533.3";
const X_USER_AGENT: &str = "Model: MAG250; Link: WiFi";
/// Sessions are reused for playback for this long, then renewed.
const SESSION_TTL: Duration = Duration::from_secs(10 * 60);
/// Pages fetched at once from a paged list.
pub const PAGE_CONCURRENCY: usize = 4;

#[derive(Clone, PartialEq, Eq)]
pub struct StalkerAccount {
    /// The portal address as entered (normalized), e.g. `http://host/c/`.
    pub portal: Url,
    /// Upper-case `00:1A:79:XX:XX:XX`.
    pub mac: String,
}

impl std::fmt::Debug for StalkerAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StalkerAccount").field("portal", &crate::logging::redact(self.portal.as_str())).finish_non_exhaustive()
    }
}

/// Checks and normalizes a MAC address (`:` or `-` separated, any case).
pub fn normalize_mac(input: &str) -> AppResult<String> {
    let hex: String = input.trim().chars().filter(|c| !matches!(c, ':' | '-' | ' ')).collect();
    if hex.len() != 12 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::InvalidInput("the MAC address must look like 00:1A:79:12:34:56".into()));
    }
    let up = hex.to_ascii_uppercase();
    Ok((0..6).map(|i| &up[i * 2..i * 2 + 2]).collect::<Vec<_>>().join(":"))
}

/// API endpoints to try for a portal address, most likely first.
pub fn endpoints(portal: &Url) -> Vec<Url> {
    let mut out: Vec<Url> = Vec::new();
    let mut push = |u: Option<Url>| {
        if let Some(u) = u {
            if !out.contains(&u) {
                out.push(u);
            }
        }
    };
    let path = portal.path().to_owned();
    if path.ends_with(".php") {
        push(Some(portal.clone()));
    }
    let root = |p: &str| {
        let mut u = portal.clone();
        u.set_path(p);
        u.set_query(None);
        u.set_fragment(None);
        u
    };
    if let Some(i) = path.find("/stalker_portal") {
        push(Some(root(&format!("{}/stalker_portal/server/load.php", &path[..i]))));
    }
    // ".../c/" is the portal's web page; the API sits beside it.
    let trimmed = path.trim_end_matches('/');
    let dir = if let Some(d) = trimmed.strip_suffix("/c") {
        d
    } else if path.ends_with(".php") {
        path.rsplit_once('/').map_or("", |(d, _)| d)
    } else {
        trimmed
    };
    push(Some(root(&format!("{dir}/portal.php"))));
    push(Some(root(&format!("{dir}/server/load.php"))));
    push(Some(root("/portal.php")));
    push(Some(root("/stalker_portal/server/load.php")));
    out
}

/// A logged-in portal session.
#[derive(Clone)]
pub struct Session {
    pub api: Url,
    pub token: String,
}

/// Request settings for a portal: the source's profile with the MAG
/// identity filled in where the user set nothing.
pub fn profile_for(account: &StalkerAccount, profile: &RequestProfile) -> RequestProfile {
    let mut p = profile.clone();
    if !p.user_agent.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        p.user_agent = Some(MAG_USER_AGENT.to_owned());
    }
    if !p.referer.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        p.referer = Some(account.portal.as_str().to_owned());
    }
    if !p.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("x-user-agent")) {
        p.headers.push(("X-User-Agent".to_owned(), X_USER_AGENT.to_owned()));
    }
    p
}

/// Secret headers for a call: the source's own, the MAC cookie and the token.
fn secrets(account: &StalkerAccount, extra: &[(String, String)], session: Option<&Session>) -> Vec<(String, String)> {
    let mut h: Vec<(String, String)> = extra.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("cookie")).cloned().collect();
    let user_cookie = extra.iter().find(|(k, _)| k.eq_ignore_ascii_case("cookie")).map(|(_, v)| format!("; {v}")).unwrap_or_default();
    h.push(("Cookie".to_owned(), format!("mac={}; stb_lang=en; timezone=UTC{user_cookie}", account.mac)));
    if let Some(s) = session {
        h.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
        h.push(("Authorization".to_owned(), format!("Bearer {}", s.token)));
    }
    h
}

/// Strings that must never appear in messages for this account.
pub fn scrub_values(account: &StalkerAccount, session: Option<&Session>) -> Vec<String> {
    let mut v = vec![account.mac.clone()];
    if let Some(s) = session {
        v.push(s.token.clone());
    }
    v
}

fn api_url(api: &Url, params: &[(&str, &str)]) -> String {
    let mut u = api.clone();
    {
        let mut q = u.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
        q.append_pair("JsHttpRequest", "1-xml");
    }
    u.into()
}

/// One API call; returns the `js` payload.
#[allow(clippy::too_many_arguments)]
async fn call_at(
    client: &Client,
    account: &StalkerAccount,
    profile: &RequestProfile,
    extra: &[(String, String)],
    api: &Url,
    session: Option<&Session>,
    params: &[(&str, &str)],
    cancel: &CancellationToken,
) -> AppResult<Value> {
    let headers = secrets(account, extra, session);
    let body = net::get_bytes(client, &api_url(api, params), &profile_for(account, profile), &headers, cancel, net::JSON_LIMIT).await?;
    let text = net::decode_text(&body);
    let t = text.trim();
    if t.to_ascii_lowercase().contains("authorization failed") || t.to_ascii_lowercase().contains("access denied") {
        return Err(AppError::Unauthorized("the portal refused this device (check the MAC address)".into()));
    }
    let v = net::parse_json(t.as_bytes())?;
    match v.get("js") {
        Some(js) => Ok(js.clone()),
        None => Err(AppError::Provider("the portal answered without data".into())),
    }
}

/// Handshake and profile: finds the portal's API and opens a session.
pub async fn connect(
    client: &Client,
    account: &StalkerAccount,
    profile: &RequestProfile,
    extra: &[(String, String)],
    cancel: &CancellationToken,
) -> AppResult<Session> {
    let mut last: Option<AppError> = None;
    for api in endpoints(&account.portal) {
        let js = match call_at(
            client,
            account,
            profile,
            extra,
            &api,
            None,
            &[("type", "stb"), ("action", "handshake"), ("token", ""), ("prehash", "0")],
            cancel,
        )
        .await
        {
            Ok(js) => js,
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(e @ AppError::Unauthorized(_)) => return Err(e),
            Err(e) => {
                last = Some(e);
                continue;
            }
        };
        let Some(token) = j::text(&js, "token") else {
            last = Some(AppError::Provider("the portal did not open a session".into()));
            continue;
        };
        let session = Session { api, token };
        let p = call_at(
            client,
            account,
            profile,
            extra,
            &session.api,
            Some(&session),
            &[
                ("type", "stb"),
                ("action", "get_profile"),
                ("hd", "1"),
                ("ver", "ImageDescription: 0.2.18-r23-250; ImageDate: Wed Aug 29 10:49:53 EEST 2018; PORTAL version: 5.6.2; API Version: JS API version: 343"),
                ("num_banks", "2"),
                ("stb_type", "MAG250"),
                ("image_version", "218"),
                ("auth_second_step", "1"),
                ("hw_version", "1.7-BD-00"),
                ("not_valid_token", "0"),
            ],
            cancel,
        )
        .await?;
        refuse_unregistered(&p)?;
        return Ok(session);
    }
    Err(last.unwrap_or_else(|| AppError::Provider("no portal API answered at this address".into())))
}

/// A profile without an id and with a blocking status means the MAC is not
/// registered (or is blocked) on this portal.
fn refuse_unregistered(profile: &Value) -> AppResult<()> {
    let blocked = matches!(j::int(profile, "status"), Some(1 | 2)) && j::text(profile, "id").is_none();
    if blocked || profile.is_array() && profile.as_array().is_some_and(Vec::is_empty) {
        let msg =
            j::text(profile, "msg").map(|m| crate::logging::redact(&m)).unwrap_or_else(|| "this MAC address is not registered on the portal".into());
        return Err(AppError::Unauthorized(msg));
    }
    Ok(())
}

/* ------------------------------------------------------------- sessions */

type SessionKey = (String, String);
static SESSIONS: LazyLock<Mutex<HashMap<SessionKey, (Session, Instant)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn key(account: &StalkerAccount) -> SessionKey {
    (account.portal.as_str().to_owned(), account.mac.clone())
}

/// A session for playback: reused while fresh.
pub async fn session(
    client: &Client,
    account: &StalkerAccount,
    profile: &RequestProfile,
    extra: &[(String, String)],
    cancel: &CancellationToken,
    renew: bool,
) -> AppResult<Session> {
    if !renew {
        if let Some((s, at)) = SESSIONS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&key(account)) {
            if at.elapsed() < SESSION_TTL {
                return Ok(s.clone());
            }
        }
    }
    let s = connect(client, account, profile, extra, cancel).await?;
    SESSIONS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(key(account), (s.clone(), Instant::now()));
    Ok(s)
}

/// A connected portal, for catalog calls.
#[derive(Clone)]
pub struct Portal {
    pub client: Client,
    pub account: StalkerAccount,
    pub profile: RequestProfile,
    pub extra: Vec<(String, String)>,
    pub session: Session,
}

impl Portal {
    pub async fn open(
        client: &Client,
        account: &StalkerAccount,
        profile: &RequestProfile,
        extra: &[(String, String)],
        cancel: &CancellationToken,
    ) -> AppResult<Self> {
        let session = connect(client, account, profile, extra, cancel).await?;
        SESSIONS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(key(account), (session.clone(), Instant::now()));
        Ok(Self { client: client.clone(), account: account.clone(), profile: profile.clone(), extra: extra.to_vec(), session })
    }

    pub async fn call(&self, params: &[(&str, &str)], cancel: &CancellationToken) -> AppResult<Value> {
        call_at(&self.client, &self.account, &self.profile, &self.extra, &self.session.api, Some(&self.session), params, cancel).await
    }

    /// One page of a paged list: the items, and how many pages there are.
    pub async fn page(&self, module: &str, extra: &[(&str, &str)], page: u32, cancel: &CancellationToken) -> AppResult<(Vec<Value>, u32)> {
        let p = page.to_string();
        let mut params: Vec<(&str, &str)> = vec![("type", module), ("action", "get_ordered_list"), ("p", &p), ("sortby", "added")];
        params.extend_from_slice(extra);
        let js = self.call(&params, cancel).await?;
        let items: Vec<Value> = j::items(js.get("data").unwrap_or(&Value::Null)).into_iter().cloned().collect();
        let total = j::int(&js, "total_items").unwrap_or(items.len() as i64).max(0) as u64;
        let per = j::int(&js, "max_page_items").filter(|n| *n > 0).unwrap_or(items.len().max(1) as i64) as u64;
        Ok((items, total.div_ceil(per.max(1)).max(1) as u32))
    }
}

/* ------------------------------------------------------------- mapping */

/// Genres / categories, without the portal's "All" pseudo-entry.
pub fn categories(js: &Value, kind: ContentKind) -> Vec<CategoryIn> {
    j::items(js)
        .into_iter()
        .filter_map(|c| {
            let id = j::text(c, "id")?;
            (id != "*").then(|| CategoryIn { kind, source_id: id, name: j::text_any(c, &["title", "name"]).unwrap_or_else(|| "Untitled".into()) })
        })
        .collect()
}

/// Only absolute http(s) images are kept (relative paths depend on the portal build).
fn image(v: &Value, keys: &[&str]) -> Option<String> {
    j::text_any(v, keys).filter(|s| s.starts_with("http://") || s.starts_with("https://"))
}

pub fn locator(kind: ContentKind, cmd: &str, series: Option<i64>) -> Value {
    let module = if kind == ContentKind::Live { "itv" } else { "vod" };
    json!({ "type": "stalker", "kind": kind.as_str(), "module": module, "cmd": cmd, "series": series })
}

pub fn channel(v: Value) -> Option<ChannelIn> {
    let id = j::text(&v, "id")?;
    let cmd = j::text(&v, "cmd")?;
    Some(ChannelIn {
        name: j::text(&v, "name").unwrap_or_else(|| format!("Channel {id}")),
        number: j::int(&v, "number"),
        category: j::text(&v, "tv_genre_id"),
        logo: image(&v, &["logo"]),
        epg_id: j::text(&v, "xmltv_id"),
        catchup_days: 0,
        locator: locator(ContentKind::Live, &cmd, None),
        source_id: id,
        raw: strip(v),
        class_source: ClassSource::Provider,
    })
}

/// A movie, or for portals that list series among movies, a series and its episodes.
pub enum VodItem {
    Movie(MovieIn),
    Series(SeriesIn, Vec<EpisodeIn>),
}

pub fn vod(v: Value) -> Option<VodItem> {
    let id = j::text(&v, "id")?;
    let cmd = j::text(&v, "cmd")?;
    let name = j::text_any(&v, &["name", "o_name"]).unwrap_or_else(|| format!("Movie {id}"));
    // The full name is kept: the writer reads what follows the year.
    let (_, title_year) = crate::ids::split_year(&name);
    let year = j::year(&v, &["year"], None).or(title_year);
    let poster = image(&v, &["screenshot_uri", "cover_big", "pic"]);
    let category = j::text(&v, "category_id");
    if j::flag(&v, "is_series") {
        let numbers: Vec<i64> = j::items(v.get("series").unwrap_or(&Value::Null)).into_iter().filter_map(Value::as_i64).collect();
        let sid = format!("vod:{id}");
        let episodes = numbers.iter().map(|n| episode(&sid, &format!("{id}:{n}"), 1, *n, &cmd, None)).collect();
        let series = SeriesIn {
            title: name.trim().to_owned(),
            year,
            category,
            poster,
            overview: j::text(&v, "description"),
            rating: rating(&v),
            source_id: sid,
            raw: strip(v),
            class_source: ClassSource::Provider,
            ..SeriesIn::default()
        };
        return Some(VodItem::Series(series, episodes));
    }
    Some(VodItem::Movie(MovieIn {
        title: name.trim().to_owned(),
        year,
        category,
        poster,
        overview: j::text(&v, "description"),
        rating: rating(&v),
        runtime_min: j::int(&v, "time").filter(|t| *t > 0).map(|t| t as i32),
        locator: locator(ContentKind::Movie, &cmd, None),
        source_id: id,
        raw: strip(v),
        class_source: ClassSource::Provider,
        ..MovieIn::default()
    }))
}

pub fn series(v: Value) -> Option<SeriesIn> {
    let id = j::text(&v, "id")?;
    let name = j::text_any(&v, &["name", "o_name"]).unwrap_or_else(|| format!("Series {id}"));
    // The full name is kept: the writer reads what follows the year.
    let (_, title_year) = crate::ids::split_year(&name);
    Some(SeriesIn {
        title: name.trim().to_owned(),
        year: j::year(&v, &["year"], None).or(title_year),
        category: j::text(&v, "category_id"),
        poster: image(&v, &["screenshot_uri", "cover_big", "pic"]),
        overview: j::text(&v, "description"),
        rating: rating(&v),
        source_id: id,
        raw: strip(v),
        class_source: ClassSource::Provider,
        ..SeriesIn::default()
    })
}

fn episode(series_source_id: &str, source_id: &str, season: i64, number: i64, cmd: &str, title: Option<String>) -> EpisodeIn {
    EpisodeIn {
        series_source_id: series_source_id.to_owned(),
        source_id: source_id.to_owned(),
        season: season.clamp(0, i64::from(i32::MAX)) as i32,
        number: number.clamp(0, i64::from(i32::MAX)) as i32,
        title: title.unwrap_or_default(),
        locator: locator(ContentKind::Series, cmd, Some(number)),
        raw: json!({}),
        class_source: ClassSource::Provider,
        ..EpisodeIn::default()
    }
}

/// Episodes from a series' season list (`type=series`, `movie_id=<series>`).
pub fn episodes(series_source_id: &str, seasons: &[Value]) -> Vec<EpisodeIn> {
    let mut out = Vec::new();
    for (i, s) in seasons.iter().enumerate() {
        let Some(cmd) = j::text(s, "cmd") else { continue };
        let season = j::int(s, "season_number")
            .or_else(|| j::text(s, "name").and_then(|n| n.split_whitespace().find_map(|w| w.parse().ok())))
            .unwrap_or(i as i64 + 1);
        let sid = j::text(s, "id").unwrap_or_else(|| season.to_string());
        for n in j::items(s.get("series").unwrap_or(&Value::Null)).into_iter().filter_map(|n| n.as_i64().or_else(|| n.as_str()?.parse().ok())) {
            out.push(episode(series_source_id, &format!("{series_source_id}:{sid}:{n}"), season, n, &cmd, None));
        }
    }
    out
}

fn rating(v: &Value) -> Option<f64> {
    ["rating_imdb", "rating_kinopoisk"].iter().find_map(|k| j::float(v, k)).filter(|r| *r > 0.0 && *r <= 10.0)
}

/// The raw record without the stream command (it may carry a session token).
fn strip(mut v: Value) -> Value {
    if let Value::Object(m) = &mut v {
        m.remove("cmd");
        m.remove("cmds");
    }
    v
}

/* ------------------------------------------------------------ playback */

/// The URL inside a portal command (`ffmpeg http://…`, `ffrt http://…`, or a bare URL).
pub fn command_url(cmd: &str) -> Option<String> {
    cmd.split_whitespace()
        .find(|w| w.starts_with("http://") || w.starts_with("https://") || w.starts_with("rtmp://") || w.starts_with("udp://"))
        .map(str::to_owned)
}

/// Asks the portal for a playable link to a stored locator. Returns the URL
/// and the strings to scrub from messages.
pub async fn create_link(
    client: &Client,
    account: &StalkerAccount,
    profile: &RequestProfile,
    extra: &[(String, String)],
    locator: &Value,
    cancel: &CancellationToken,
) -> AppResult<(String, Vec<String>)> {
    let cmd = locator.get("cmd").and_then(Value::as_str).ok_or_else(|| AppError::InvalidInput("stream command missing".into()))?;
    let module = locator.get("module").and_then(Value::as_str).unwrap_or("itv");
    let series = locator.get("series").and_then(Value::as_i64).map(|n| n.to_string()).unwrap_or_default();
    let mut renew = false;
    loop {
        let s = session(client, account, profile, extra, cancel, renew).await?;
        let params = [
            ("type", module),
            ("action", "create_link"),
            ("cmd", cmd),
            ("series", series.as_str()),
            ("forced_storage", "0"),
            ("disable_ad", "0"),
            ("download", "0"),
        ];
        match call_at(client, account, profile, extra, &s.api, Some(&s), &params, cancel).await {
            Ok(js) => {
                let url = j::text(&js, "cmd")
                    .and_then(|c| command_url(&c))
                    .ok_or_else(|| AppError::Provider("the portal did not return a stream link".into()))?;
                return Ok((url, scrub_values(account, Some(&s))));
            }
            // An expired session: open a new one once.
            Err(AppError::Unauthorized(_) | AppError::Provider(_)) if !renew => renew = true,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Reply, TestServer};

    #[test]
    fn mac_addresses_are_normalized() {
        assert_eq!(normalize_mac("00-1a-79-ab-cd-ef").unwrap(), "00:1A:79:AB:CD:EF");
        assert_eq!(normalize_mac(" 001A79ABCDEF ").unwrap(), "00:1A:79:AB:CD:EF");
        assert!(normalize_mac("00:1A:79:AB:CD").is_err());
        assert!(normalize_mac("zz:1A:79:AB:CD:EF").is_err());
    }

    #[test]
    fn endpoints_follow_the_portal_address() {
        let e = |s: &str| endpoints(&Url::parse(s).unwrap()).into_iter().map(String::from).collect::<Vec<_>>();
        assert_eq!(e("http://h:8080/c/")[0], "http://h:8080/portal.php");
        assert_eq!(e("http://h/stalker_portal/c/")[0], "http://h/stalker_portal/server/load.php");
        assert_eq!(e("http://h/x/portal.php")[0], "http://h/x/portal.php");
        assert!(e("http://h/").contains(&"http://h/stalker_portal/server/load.php".to_owned()));
    }

    #[test]
    fn mapping_keeps_commands_out_of_raw_rows() {
        let c =
            channel(json!({"id": "7", "name": "News", "number": "3", "cmd": "ffrt http://localhost/ch/7", "tv_genre_id": "2", "logo": "logo.png"}))
                .unwrap();
        assert_eq!((c.name.as_str(), c.number, c.category.as_deref(), c.logo.as_deref()), ("News", Some(3), Some("2"), None));
        assert_eq!(c.locator["cmd"], "ffrt http://localhost/ch/7");
        assert!(c.raw.get("cmd").is_none());

        let Some(VodItem::Series(s, eps)) = vod(json!({"id": "9", "name": "Show", "cmd": "/media/9.mpg", "is_series": "1", "series": [1, 2]})) else {
            panic!()
        };
        assert_eq!((s.source_id.as_str(), eps.len(), eps[1].number), ("vod:9", 2, 2));
        assert_eq!(eps[1].locator["series"], 2);
        let Some(VodItem::Movie(m)) = vod(json!({"id": "5", "name": "Heat (1995)", "cmd": "/media/5.mpg", "time": "170"})) else { panic!() };
        assert_eq!((m.title.as_str(), m.year, m.runtime_min), ("Heat (1995)", Some(1995), Some(170)));

        let eps = episodes(
            "44",
            &[json!({"id": "44:1", "name": "Season 1", "cmd": "c1", "series": [1, 2, 3]}), json!({"name": "Season 2", "cmd": "c2", "series": ["1"]})],
        );
        assert_eq!(eps.iter().map(|e| (e.season, e.number)).collect::<Vec<_>>(), [(1, 1), (1, 2), (1, 3), (2, 1)]);
        assert_eq!(command_url("ffmpeg http://cdn/play?token=x"), Some("http://cdn/play?token=x".into()));
    }

    fn portal(server: &TestServer) -> StalkerAccount {
        StalkerAccount { portal: Url::parse(&server.url("/c/")).unwrap(), mac: "00:1A:79:00:00:01".into() }
    }

    #[tokio::test]
    async fn handshake_sends_the_mac_and_links_need_the_token() {
        let server = TestServer::start(|r| {
            if r.path != "/portal.php" {
                return Reply::status(404);
            }
            let cookie = r.header("cookie").unwrap_or_default();
            if !cookie.contains("mac=00:1A:79:00:00:01") {
                return Reply::text(200, "Authorization failed.");
            }
            let authed = r.header("authorization").as_deref() == Some("Bearer T0K3N");
            match (r.query_param("action").as_deref(), authed) {
                (Some("handshake"), _) => Reply::text(200, r#"{"js":{"token":"T0K3N"}}"#),
                (Some("get_profile"), true) => Reply::text(200, r#"{"js":{"id":"12","status":0}}"#),
                (Some("create_link"), true) => {
                    let query = Url::parse(&format!("http://x/?{}", r.query)).unwrap();
                    let cmd = query.query_pairs().find(|(k, _)| k == "cmd").map(|(_, v)| v.into_owned());
                    assert_eq!(cmd.as_deref(), Some("ffrt http://localhost/ch/7"));
                    Reply::text(200, r#"{"js":{"cmd":"ffmpeg http://cdn.example/live/7.ts?play_token=abc"}}"#)
                }
                _ => Reply::text(200, "Authorization failed."),
            }
        })
        .await;
        let client = net::build_client().unwrap();
        let account = portal(&server);
        let cancel = CancellationToken::new();
        let loc = locator(ContentKind::Live, "ffrt http://localhost/ch/7", None);
        let (url, scrub) = create_link(&client, &account, &RequestProfile::default(), &[], &loc, &cancel).await.unwrap();
        assert_eq!(url, "http://cdn.example/live/7.ts?play_token=abc");
        assert!(scrub.contains(&"T0K3N".to_owned()) && scrub.contains(&account.mac));
        let ua = server.requests()[0].header("user-agent").unwrap();
        assert!(ua.contains("MAG200"), "portals expect a set-top box: {ua}");

        let wrong = StalkerAccount { mac: "00:1A:79:00:00:02".into(), ..account };
        let err = connect(&client, &wrong, &RequestProfile::default(), &[], &cancel).await.err().unwrap();
        assert!(matches!(err, AppError::Unauthorized(_)), "{err:?}");
    }

    #[tokio::test]
    async fn an_unregistered_mac_is_refused() {
        let server = TestServer::start(|r| match r.query_param("action").as_deref() {
            Some("handshake") => Reply::text(200, r#"{"js":{"token":"T"}}"#),
            Some("get_profile") => Reply::text(200, r#"{"js":{"id":null,"status":1,"msg":"Device not registered"}}"#),
            _ => Reply::status(404),
        })
        .await;
        let client = net::build_client().unwrap();
        let err = connect(&client, &portal(&server), &RequestProfile::default(), &[], &CancellationToken::new()).await.err().unwrap();
        assert!(matches!(&err, AppError::Unauthorized(m) if m.contains("not registered")), "{err:?}");
    }
}
