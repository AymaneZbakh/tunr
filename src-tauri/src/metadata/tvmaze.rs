//! TVmaze (series). Data licensed CC BY-SA 4.0: commercial use is allowed
//! with credit to TVmaze (a link back) under ShareAlike; images may be
//! hotlinked from its CDN. Documented rate limit: at least 20 calls / 10 s per
//! IP; this adapter stays well below it.

use std::time::Duration;

use reqwest::{Client, Url};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::adapters::{language_code, plain_text, CommercialUse, MetadataAdapter, Query, Search, SourceInfo};
use super::matcher::{Candidate, ExternalId, MediaKind, Rating};
use crate::error::AppError;
use crate::net::{self, RequestProfile};

pub const SERVICE: &str = "tvmaze";
pub const BASE: &str = "https://api.tvmaze.com";

pub struct TvMaze {
    pub client: Client,
    pub base: String,
}

impl TvMaze {
    pub fn new(client: Client) -> Self {
        Self { client, base: BASE.to_owned() }
    }
}

fn year(v: &Value) -> Option<i32> {
    v.as_str()?.get(..4)?.parse().ok()
}

fn https(v: &Value) -> Option<String> {
    v.as_str().filter(|s| s.starts_with("https://") || s.starts_with("http://")).map(str::to_owned)
}

/// One show from a `/search/shows` result.
pub fn candidate(show: &Value) -> Option<Candidate> {
    let id = show.get("id")?.as_i64()?;
    let title = show.get("name")?.as_str()?.trim().to_owned();
    if title.is_empty() {
        return None;
    }
    let externals = show.get("externals").cloned().unwrap_or(Value::Null);
    let mut ids = Vec::new();
    if let Some(imdb) = externals.get("imdb").and_then(Value::as_str).filter(|s| s.starts_with("tt")) {
        ids.push(ExternalId { scheme: "imdb".into(), value: imdb.to_owned() });
    }
    if let Some(tvdb) = externals.get("thetvdb").and_then(Value::as_i64) {
        ids.push(ExternalId { scheme: "thetvdb".into(), value: tvdb.to_string() });
    }
    let rating = show
        .get("rating")
        .and_then(|r| r.get("average"))
        .and_then(Value::as_f64)
        .filter(|r| (0.0..=10.0).contains(r))
        .map(|value| Rating { value, scale: 10.0 });
    let image = show.get("image").cloned().unwrap_or(Value::Null);
    Some(Candidate {
        service: SERVICE.into(),
        external_id: id.to_string(),
        kind: MediaKind::Series,
        title,
        alternates: Vec::new(),
        year: show.get("premiered").and_then(year),
        language: show.get("language").and_then(Value::as_str).and_then(language_code).map(str::to_owned),
        ids,
        rating,
        genres: show
            .get("genres")
            .and_then(Value::as_array)
            .map(|g| g.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default(),
        overview: show.get("summary").and_then(Value::as_str).and_then(plain_text),
        poster: image.get("medium").and_then(https),
        poster_large: image.get("original").and_then(https),
        url: show.get("url").and_then(https),
    })
}

/// The search for a guide programme: its title without the guide's
/// additions (episode numbers, tags). None when nothing is left to search.
pub fn programme_query(title: &str) -> Option<Query> {
    let clean = super::title::parse(title).title;
    let clean = clean.trim();
    (!crate::ids::normalize_title(clean).is_empty()).then(|| Query { kind: MediaKind::Series, title: clean.to_owned(), year: None })
}

/// The shows whose title is exactly `title` (once normalized), in TVmaze's
/// order: several shows can share a name (a remake, another country's
/// version), so all of them are kept, for the user to see which is which.
pub fn same_title(title: &str, found: Vec<Candidate>) -> Vec<Candidate> {
    const MOST: usize = 5;
    let wanted = crate::ids::normalize_title(title);
    found.into_iter().filter(|c| crate::ids::normalize_title(&c.title) == wanted).take(MOST).collect()
}

pub fn parse_search(body: &Value) -> Vec<Candidate> {
    body.as_array().map(|a| a.iter().filter_map(|r| r.get("show")).filter_map(candidate).collect()).unwrap_or_default()
}

impl MetadataAdapter for TvMaze {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: SERVICE.into(),
            name: "TVmaze".into(),
            kinds: vec![MediaKind::Series],
            license: "CC BY-SA 4.0".into(),
            commercial: CommercialUse::Allowed,
            attribution: Some("Series data and images from TVmaze (CC BY-SA)".into()),
            homepage: Some("https://www.tvmaze.com".into()),
            online: true,
            unavailable: None,
        }
    }

    fn min_interval(&self) -> Duration {
        // ≈ 16 requests / 10 s at most, under the documented 20 / 10 s.
        Duration::from_millis(600)
    }

    fn search<'a>(&'a self, query: &'a Query, cancel: &'a CancellationToken) -> Search<'a> {
        Box::pin(async move {
            if query.kind != MediaKind::Series {
                return Ok(Vec::new());
            }
            let mut url = Url::parse(&format!("{}/search/shows", self.base)).map_err(|e| AppError::Internal(format!("tvmaze url: {e}")))?;
            url.query_pairs_mut().append_pair("q", &query.title);
            let body = net::get_bytes(&self.client, url.as_str(), &RequestProfile::default(), &[], cancel, 4 * 1024 * 1024).await?;
            Ok(parse_search(&net::parse_json(&body)?))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_programme_is_only_shows_of_its_exact_title() {
        let q = programme_query("The Wire S01E03").expect("a title");
        assert_eq!(q.title, "The Wire");
        let found = parse_search(&json!([
            {"show": {"id": 1, "name": "Wire in the Blood"}},
            {"show": {"id": 2, "name": "The Wire"}},
            {"show": {"id": 3, "name": "the wire"}}
        ]));
        let ids: Vec<String> = same_title(&q.title, found).into_iter().map(|c| c.external_id).collect();
        assert_eq!(ids, ["2", "3"], "close is not the same; namesakes are all kept, in order");
        assert!(programme_query("  ").is_none());
    }

    #[test]
    fn parses_search_results_without_inventing_fields() {
        let body = json!([
            {"score": 0.9, "show": {"id": 179, "url": "https://www.tvmaze.com/shows/179/the-wire", "name": "The Wire", "language": "English",
              "genres": ["Drama", "Crime"], "premiered": "2002-06-02", "rating": {"average": 9.3},
              "image": {"medium": "https://static.tvmaze.com/m.jpg", "original": "https://static.tvmaze.com/o.jpg"},
              "summary": "<p>Baltimore drug scene.</p>", "externals": {"imdb": "tt0306414", "thetvdb": 79126}}},
            {"score": 0.5, "show": {"id": 5, "name": "Wire in the Blood", "premiered": null, "rating": {"average": null}, "image": null, "genres": []}}
        ]);
        let c = parse_search(&body);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].external_id.as_str(), c[0].year, c[0].language.as_deref()), ("179", Some(2002), Some("en")));
        assert_eq!(c[0].rating.as_ref().map(|r| r.value), Some(9.3));
        assert_eq!(c[0].ids[0], ExternalId { scheme: "imdb".into(), value: "tt0306414".into() });
        assert_eq!(c[0].overview.as_deref(), Some("Baltimore drug scene."));
        // Missing stays missing.
        assert!(c[1].rating.is_none() && c[1].year.is_none() && c[1].poster.is_none() && c[1].genres.is_empty());
    }
}
