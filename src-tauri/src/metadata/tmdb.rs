//! TMDB (films and series), with the user's own API key.
//!
//! TMDB's API terms allow free use for non-commercial purposes; a product
//! that is sold needs a commercial agreement with TMDB. So the app never
//! ships a key: each user may add their own (Settings), and lookups then run
//! under that user's agreement with TMDB. Credit required by the terms:
//! "This product uses the TMDB API but is not endorsed or certified by TMDB."
//!
//! The key is kept in the system's secure credential store, never in the
//! database or the logs (the log scrubber masks `api_key=` and bearer tokens).
//! Rate: TMDB allows about 50 requests a second; this adapter makes at most 4.

use std::time::Duration;

use reqwest::{Client, Url};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::adapters::{plain_text, CommercialUse, MetadataAdapter, Query, Search, SourceInfo};
use super::matcher::{Candidate, MediaKind, Rating};
use crate::error::{AppError, AppResult};
use crate::net::{self, RequestProfile};

pub const SERVICE: &str = "tmdb";
pub const BASE: &str = "https://api.themoviedb.org/3";
/// Where the key is kept in the credential store.
pub const VAULT_ACCOUNT: &str = "metadata:tmdb-api-key";
pub const ATTRIBUTION: &str = "This product uses the TMDB API but is not endorsed or certified by TMDB.";
const IMAGES: &str = "https://image.tmdb.org/t/p";
/// Fewer votes than this make a rating too uncertain to show.
const MIN_VOTES: i64 = 10;

pub struct Tmdb {
    pub client: Client,
    pub base: String,
    pub key: String,
}

/// A TMDB key is either a v3 API key (32 hex characters, sent as a query
/// parameter) or a v4 read access token (a long JWT, sent as a bearer token).
fn is_token(key: &str) -> bool {
    key.len() > 40 && key.contains('.')
}

/// What a pasted key must look like before it is even tried.
pub fn plausible(key: &str) -> bool {
    let key = key.trim();
    (key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        || (is_token(key) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
}

impl Tmdb {
    async fn get(&self, path: &str, params: &[(&str, String)], cancel: &CancellationToken) -> AppResult<Value> {
        let mut url = Url::parse(&format!("{}{path}", self.base)).map_err(|e| AppError::Internal(format!("tmdb url: {e}")))?;
        {
            let mut q = url.query_pairs_mut();
            for (k, v) in params {
                q.append_pair(k, v);
            }
            if !is_token(&self.key) {
                q.append_pair("api_key", &self.key);
            }
        }
        let headers = if is_token(&self.key) { vec![("Authorization".to_owned(), format!("Bearer {}", self.key))] } else { Vec::new() };
        let body = net::get_bytes(&self.client, url.as_str(), &RequestProfile::default(), &headers, cancel, 4 * 1024 * 1024).await?;
        net::parse_json(&body)
    }

    /// Checks the key with TMDB (a 401 means it was refused).
    pub async fn check(&self, cancel: &CancellationToken) -> AppResult<()> {
        self.get("/configuration", &[], cancel).await.map(|_| ())
    }
}

fn year(v: Option<&Value>) -> Option<i32> {
    v?.as_str()?.get(..4)?.parse().ok()
}

/// TMDB's genre ids, which are fixed (its /genre lists), by name.
fn genre(id: i64) -> Option<&'static str> {
    Some(match id {
        28 => "Action",
        12 => "Adventure",
        16 => "Animation",
        35 => "Comedy",
        80 => "Crime",
        99 => "Documentary",
        18 => "Drama",
        10751 => "Family",
        14 => "Fantasy",
        36 => "History",
        27 => "Horror",
        10402 => "Music",
        9648 => "Mystery",
        10749 => "Romance",
        878 => "Science Fiction",
        10770 => "TV Movie",
        53 => "Thriller",
        10752 => "War",
        37 => "Western",
        10759 => "Action & Adventure",
        10762 => "Kids",
        10763 => "News",
        10764 => "Reality",
        10765 => "Sci-Fi & Fantasy",
        10766 => "Soap",
        10767 => "Talk",
        10768 => "War & Politics",
        _ => return None,
    })
}

/// One film or series from a search result.
pub fn candidate(v: &Value, kind: MediaKind) -> Option<Candidate> {
    let id = v.get("id")?.as_i64()?;
    let (name, original, date, page) = match kind {
        MediaKind::Movie => ("title", "original_title", "release_date", "movie"),
        MediaKind::Series => ("name", "original_name", "first_air_date", "tv"),
    };
    let title = v.get(name)?.as_str()?.trim().to_owned();
    if title.is_empty() {
        return None;
    }
    let alternates = v
        .get(original)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|o| !o.is_empty() && *o != title)
        .map(|o| vec![o.to_owned()])
        .unwrap_or_default();
    let votes = v.get("vote_count").and_then(Value::as_i64).unwrap_or(0);
    let rating = v
        .get("vote_average")
        .and_then(Value::as_f64)
        .filter(|r| votes >= MIN_VOTES && *r > 0.0 && *r <= 10.0)
        .map(|value| Rating { value: (value * 10.0).round() / 10.0, scale: 10.0 });
    let poster = v.get("poster_path").and_then(Value::as_str).filter(|p| p.starts_with('/'));
    Some(Candidate {
        service: SERVICE.into(),
        external_id: id.to_string(),
        kind,
        title,
        alternates,
        year: year(v.get(date)),
        language: v.get("original_language").and_then(Value::as_str).filter(|l| l.len() == 2).map(str::to_owned),
        ids: Vec::new(),
        rating,
        genres: v
            .get("genre_ids")
            .and_then(Value::as_array)
            .map(|g| g.iter().filter_map(Value::as_i64).filter_map(genre).map(str::to_owned).collect())
            .unwrap_or_default(),
        overview: v.get("overview").and_then(Value::as_str).and_then(plain_text),
        poster: poster.map(|p| format!("{IMAGES}/w342{p}")),
        poster_large: poster.map(|p| format!("{IMAGES}/w780{p}")),
        url: Some(format!("https://www.themoviedb.org/{page}/{id}")),
    })
}

pub fn parse_search(body: &Value, kind: MediaKind) -> Vec<Candidate> {
    body.get("results").and_then(Value::as_array).map(|a| a.iter().filter_map(|r| candidate(r, kind)).collect()).unwrap_or_default()
}

/// How TMDB shows in Settings, with or without a key.
pub fn info(configured: bool) -> SourceInfo {
    SourceInfo {
        id: SERVICE.into(),
        name: "TMDB".into(),
        kinds: vec![MediaKind::Movie, MediaKind::Series],
        license: "TMDB API terms, with your own API key".into(),
        commercial: CommercialUse::RequiresLicense,
        attribution: Some(ATTRIBUTION.into()),
        homepage: Some("https://www.themoviedb.org".into()),
        online: true,
        unavailable: (!configured).then(|| "Add your TMDB API key to use it.".into()),
    }
}

impl MetadataAdapter for Tmdb {
    fn info(&self) -> SourceInfo {
        info(true)
    }

    fn min_interval(&self) -> Duration {
        Duration::from_millis(250)
    }

    fn search<'a>(&'a self, query: &'a Query, cancel: &'a CancellationToken) -> Search<'a> {
        Box::pin(async move {
            let (path, year_param) = match query.kind {
                MediaKind::Movie => ("/search/movie", "primary_release_year"),
                MediaKind::Series => ("/search/tv", "first_air_date_year"),
            };
            let mut params = vec![("query", query.title.clone()), ("include_adult", "false".to_owned())];
            if let Some(y) = query.year {
                params.push((year_param, y.to_string()));
            }
            let body = self.get(path, &params, cancel).await?;
            Ok(parse_search(&body, query.kind))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_key_shapes_tmdb_issues_are_accepted() {
        assert!(plausible("0123456789abcdef0123456789ABCDEF"));
        assert!(plausible("eyJhbGciOiJIUzI1NiJ9.eyJhdWQiOiIxMjMiLCJzdWIiOiI0NTYifQ.c2lnbmF0dXJlLXBhcnQtaGVyZQ"));
        assert!(!plausible("short"));
        assert!(!plausible("0123456789abcdef0123456789abcdeg"), "not hex");
        assert!(!plausible("key with spaces and.dots.that is long enough to pass"));
    }

    #[test]
    fn parses_films_and_series_without_inventing_fields() {
        let films = parse_search(
            &json!({"results": [
                {"id": 603, "title": "The Matrix", "original_title": "The Matrix", "release_date": "1999-03-30", "vote_average": 8.217, "vote_count": 26000,
                 "genre_ids": [28, 878], "overview": "A hacker learns the truth.", "poster_path": "/m.jpg", "original_language": "en"},
                {"id": 1, "title": "Matrix (fan film)", "release_date": "", "vote_average": 9.5, "vote_count": 2, "genre_ids": [], "poster_path": null}
            ]}),
            MediaKind::Movie,
        );
        assert_eq!(films.len(), 2);
        let m = &films[0];
        assert_eq!((m.external_id.as_str(), m.year, m.language.as_deref()), ("603", Some(1999), Some("en")));
        assert_eq!(m.rating.as_ref().map(|r| r.value), Some(8.2));
        assert_eq!(m.genres, ["Action", "Science Fiction"]);
        assert_eq!(m.poster.as_deref(), Some("https://image.tmdb.org/t/p/w342/m.jpg"));
        assert_eq!(m.url.as_deref(), Some("https://www.themoviedb.org/movie/603"));
        assert!(m.alternates.is_empty(), "the original title is the same");
        // Two votes are not a rating; missing stays missing.
        assert!(films[1].rating.is_none() && films[1].year.is_none() && films[1].poster.is_none());

        let shows = parse_search(
            &json!({"results": [{"id": 62560, "name": "Mr. Robot", "original_name": "Mr. Robot", "first_air_date": "2015-05-27", "vote_average": 8.2, "vote_count": 5000, "genre_ids": [80, 18]}]}),
            MediaKind::Series,
        );
        assert_eq!((shows[0].title.as_str(), shows[0].year, shows[0].kind), ("Mr. Robot", Some(2015), MediaKind::Series));
        assert_eq!(shows[0].url.as_deref(), Some("https://www.themoviedb.org/tv/62560"));
    }
}
