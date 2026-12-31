//! Identification end to end against local stand-ins for TVmaze and
//! Wikidata: accepted matches, refused ambiguity, verified identifiers,
//! rate limiting, provenance and user corrections.

use std::time::Instant;

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::enrich::{adapters, Endpoints, MetadataService};
use super::matcher::MatchStatus;
use super::*;
use crate::catalog::write::replace_playlist;
use crate::catalog::{CatalogBatch, ClassSource, MovieIn, SeriesIn};
use crate::connections::{self, MemoryVault, ProviderInput, ProviderKind};
use crate::db::Database;
use crate::testkit::{Reply, TestServer};

fn series(id: &str, title: &str, year: Option<i32>) -> SeriesIn {
    SeriesIn {
        source_id: id.into(),
        title: title.into(),
        year,
        category: None,
        poster: None,
        overview: None,
        rating: None,
        added_at: Some(1),
        raw: json!({}),
        class_source: ClassSource::Default,
    }
}

fn movie(id: &str, title: &str, raw: Value) -> MovieIn {
    MovieIn {
        source_id: id.into(),
        title: title.into(),
        year: None,
        category: None,
        poster: None,
        overview: None,
        rating: Some(9.9),
        runtime_min: None,
        added_at: Some(1),
        container: None,
        locator: json!({"type": "url", "url": "http://h/m.mkv"}),
        raw,
        class_source: ClassSource::Default,
    }
}

fn show(id: i64, name: &str, premiered: &str, rating: f64) -> Value {
    json!({"show": {"id": id, "name": name, "premiered": premiered, "language": "English", "genres": ["Drama"],
        "rating": {"average": rating}, "url": format!("https://www.tvmaze.com/shows/{id}"),
        "image": {"medium": format!("https://static.tvmaze.com/{id}m.jpg"), "original": format!("https://static.tvmaze.com/{id}o.jpg")}}})
}

fn claim(v: Value) -> Value {
    json!({"mainsnak": {"datavalue": {"value": v}}})
}

fn film(id: &str, label: &str, date: &str, tmdb: &str) -> Value {
    json!({"id": id, "labels": {"en": {"value": label}}, "claims": {
        "P31": [claim(json!({"id": "Q11424"}))], "P577": [claim(json!({"time": date}))],
        "P4947": [claim(json!(tmdb))], "P136": [claim(json!({"id": "Q959790"}))]}})
}

const TMDB_KEY: &str = "0123456789abcdef0123456789abcdef";

async fn fake_services() -> TestServer {
    TestServer::start(|r| {
        let q = r.query_param("q").unwrap_or_default().replace("%20", " ").replace('+', " ");
        // TMDB answers only with the right key, as TMDB does.
        if r.path.starts_with("/tmdb/") && r.query_param("api_key").as_deref() != Some(TMDB_KEY) {
            return Reply::status(401);
        }
        let body = match (r.path.as_str(), r.query_param("action").as_deref()) {
            ("/tmdb/configuration", _) => json!({"images": {}}),
            ("/tmdb/search/movie", _) if r.query_param("query").as_deref() == Some("Heat") => json!({"results": [
                {"id": 949, "title": "Heat", "original_title": "Heat", "release_date": "1995-12-15", "vote_average": 7.94, "vote_count": 7000,
                 "genre_ids": [80, 18], "overview": "A crew of thieves.", "poster_path": "/heat.jpg", "original_language": "en"}]}),
            ("/tmdb/search/movie" | "/tmdb/search/tv", _) => json!({"results": []}),
            ("/search/shows", _) if q == "The Wire" => json!([show(179, "The Wire", "2002-06-02", 9.3)]),
            ("/search/shows", _) if q == "Dune" => json!([show(1, "Dune", "2000-12-03", 7.0), show(2, "Dune", "2021-01-01", 6.0)]),
            ("/search/shows", _) => json!([]),
            ("/w/api.php", Some("wbsearchentities")) => json!({"search": [{"id": "Q1"}, {"id": "Q2"}]}),
            ("/w/api.php", Some("wbgetentities")) if r.query_param("props").as_deref() == Some("labels") => {
                json!({"entities": {"Q959790": {"labels": {"en": {"value": "crime film"}}}}})
            }
            ("/w/api.php", Some("wbgetentities")) => json!({"entities": {
                "Q1": film("Q1", "Heat", "+1995-12-15T00:00:00Z", "949"),
                "Q2": film("Q2", "Heat", "+1972-10-01T00:00:00Z", "5000")}}),
            _ => return Reply::status(404),
        };
        Reply::text(200, &body.to_string())
    })
    .await
}

struct Fixture {
    db: Database,
    service: std::sync::Arc<MetadataService>,
    server: TestServer,
}

async fn fixture() -> Fixture {
    let db = Database::open_in_memory().unwrap();
    let vault = MemoryVault::default();
    let input = ProviderInput { kind: ProviderKind::M3u, name: "A".into(), config: json!({}), secret: None };
    let p = db.with_conn(|c| connections::create(c, &vault, &input)).unwrap().playlists[0].id.clone();
    let batch = CatalogBatch {
        series: vec![series("s1", "EN: The Wire (2002) 1080p", None), series("s2", "Dune", None)],
        movies: vec![movie("m1", "FR: Heat (1995) MULTI 1080p", json!({"tmdb": "949"}))],
        ..CatalogBatch::default()
    };
    db.with_conn(|c| replace_playlist(c, &p, &batch, None)).unwrap();
    let server = fake_services().await;
    let endpoints = Endpoints { tvmaze: server.base(), tmdb: server.url("/tmdb"), wikidata: server.url("/w/api.php"), contact: Some("https://example.invalid/tunr".into()) };
    let service = MetadataService::new(db.clone(), endpoints).unwrap();
    Fixture { db, service, server }
}

fn target(db: &Database, table: &str, title: &str) -> MetaTarget {
    let id: i64 = db.with_conn(|c| Ok(c.query_row(&format!("SELECT id FROM {table} WHERE title = ?1"), [title], |r| r.get(0))?)).unwrap();
    if table == "movies" {
        MetaTarget::Movie(crate::ids::MovieId(id))
    } else {
        MetaTarget::Series(crate::ids::SeriesId(id))
    }
}

#[tokio::test]
async fn identifies_conservatively_with_provenance() {
    let f = fixture().await;
    let list = adapters(f.service.client(), f.service.endpoints(), None);
    let cancel = CancellationToken::new();

    // Cleaned title + year: The Wire (2002) is TVmaze 179.
    let wire = target(&f.db, "series", "The Wire");
    let started = Instant::now();
    assert!(f.service.identify(wire, &list, &cancel).await.unwrap());
    let m = f.db.with_conn(|c| stored_matches(c, wire)).unwrap();
    let tv = m.iter().find(|m| m.service == "tvmaze").expect("tvmaze match");
    assert_eq!((tv.external_id.as_str(), tv.status), ("179", MatchStatus::Matched));
    assert_eq!(tv.record.as_ref().and_then(|r| r.rating.as_ref()).map(|r| r.value), Some(9.3));
    assert_eq!(tv.provenance["evidence"], json!(["title", "year 2002"]));
    assert_eq!(tv.provenance["query"]["title"], json!("The Wire"));

    // "Dune" without a year: two shows share the name, so neither is chosen.
    let dune = target(&f.db, "series", "Dune");
    f.service.identify(dune, &list, &cancel).await.unwrap();
    assert!(f.db.with_conn(|c| stored_matches(c, dune)).unwrap().iter().all(|m| m.service != "tvmaze"));
    let outcome: String = f
        .db
        .with_conn(|c| Ok(c.query_row("SELECT outcome FROM metadata_attempts WHERE series_id = ?1 AND service = 'tvmaze'", [match dune { MetaTarget::Series(s) => s.0, _ => 0 }], |r| r.get(0))?))
        .unwrap();
    assert!(outcome.contains("ambiguous"), "{outcome}");
    // Two TVmaze lookups back to back respect the service's pace.
    assert!(started.elapsed().as_millis() >= 600, "rate limited");

    // The film: Wikidata, by title + year and the TMDB id the listing carries.
    let heat = target(&f.db, "movies", "Heat");
    f.service.identify(heat, &list, &cancel).await.unwrap();
    let m = f.db.with_conn(|c| stored_matches(c, heat)).unwrap();
    let wd = m.iter().find(|m| m.service == "wikidata").expect("wikidata match");
    assert_eq!((wd.external_id.as_str(), wd.status, wd.confidence), ("Q1", MatchStatus::Matched, 1.0));
    assert_eq!(wd.record.as_ref().unwrap().genres, vec!["Crime"]);
    assert!(wd.record.as_ref().unwrap().rating.is_none(), "Wikidata gives no rating; none is made up");
    let ua = f.server.requests().iter().find(|r| r.path == "/w/api.php").and_then(|r| r.header("user-agent")).unwrap();
    assert!(ua.contains("https://example.invalid/tunr"), "Wikimedia User-Agent carries the contact: {ua}");

    // Asked once: a second pass makes no request.
    let before = f.server.requests().len();
    assert!(!f.service.identify(wire, &list, &cancel).await.unwrap());
    assert_eq!(f.server.requests().len(), before);
}

#[tokio::test]
async fn user_corrections_confirm_reject_and_retitle() {
    let f = fixture().await;
    let list = adapters(f.service.client(), f.service.endpoints(), None);
    let cancel = CancellationToken::new();
    let wire = target(&f.db, "series", "The Wire");
    f.service.identify(wire, &list, &cancel).await.unwrap();

    // "Not this title": gone, and not proposed again on the next lookup.
    f.db.with_conn(|c| reject(c, wire, "tvmaze")).unwrap();
    f.db.with_conn(|c| forget_attempts(c, wire)).unwrap();
    f.service.identify(wire, &list, &cancel).await.unwrap();
    assert!(f.db.with_conn(|c| stored_matches(c, wire)).unwrap().iter().all(|m| m.service != "tvmaze"));

    // A corrected title is what gets looked up; the user confirms the result.
    let dune = target(&f.db, "series", "Dune");
    f.db.with_conn(|c| correct(c, dune, Some("The Wire"), Some(2002))).unwrap();
    f.service.identify(dune, &list, &cancel).await.unwrap();
    let m = f.db.with_conn(|c| stored_matches(c, dune)).unwrap();
    assert_eq!(m[0].external_id, "179");
    f.db.with_conn(|c| confirm(c, dune, "tvmaze")).unwrap();
    let m = f.db.with_conn(|c| stored_matches(c, dune)).unwrap();
    assert_eq!((m[0].status, m[0].provenance["method"].as_str()), (MatchStatus::Confirmed, Some("user")));

    // A confirmed match survives automatic lookups.
    f.db.with_conn(|c| correct(c, dune, Some("Dune"), None)).unwrap();
    f.service.identify(dune, &list, &cancel).await.unwrap();
    assert_eq!(f.db.with_conn(|c| stored_matches(c, dune)).unwrap()[0].status, MatchStatus::Confirmed);
}

#[test]
fn local_item_uses_listings_but_distrusts_conflicting_ids() {
    let db = Database::open_in_memory().unwrap();
    let vault = MemoryVault::default();
    let input = ProviderInput { kind: ProviderKind::M3u, name: "A".into(), config: json!({}), secret: None };
    let p = db.with_conn(|c| connections::create(c, &vault, &input)).unwrap().playlists[0].id.clone();
    let batch = CatalogBatch {
        movies: vec![
            movie("a", "Léon (1994) VOSTFR", json!({"tmdb": "101"})),
            movie("b", "Léon (1994) 4K", json!({"tmdb_id": 102})),
            movie("c", "Nikita / La Femme Nikita (1990)", json!({"tmdb_id": 9322})),
        ],
        ..CatalogBatch::default()
    };
    db.with_conn(|c| replace_playlist(c, &p, &batch, None)).unwrap();
    let t = target(&db, "movies", "Léon");
    let item = db.with_conn(|c| local_item(c, t)).unwrap();
    assert_eq!((item.title.as_str(), item.year), ("Léon", Some(1994)));
    assert!(item.languages.contains(&"vostfr".to_owned()));
    assert!(item.ids.is_empty(), "listings disagree on the TMDB id: neither is used");
    let n = target(&db, "movies", "Nikita");
    let nikita = db.with_conn(|c| local_item(c, n)).unwrap();
    assert_eq!(nikita.alternates, vec!["La Femme Nikita"]);
    assert_eq!(nikita.ids, vec![super::matcher::ExternalId { scheme: "tmdb-movie".into(), value: "9322".into() }]);
}

#[test]
fn lookups_use_the_cleaned_title_but_corrections_as_written() {
    let db = Database::open_in_memory().unwrap();
    let vault = MemoryVault::default();
    let input = ProviderInput { kind: ProviderKind::M3u, name: "A".into(), config: json!({}), secret: None };
    let p = db.with_conn(|c| connections::create(c, &vault, &input)).unwrap().playlists[0].id.clone();
    let batch = CatalogBatch { movies: vec![movie("a", "Heat (1995)", json!({}))], ..CatalogBatch::default() };
    db.with_conn(|c| replace_playlist(c, &p, &batch, None)).unwrap();
    let t = target(&db, "movies", "Heat");
    // A row saved by an older build, before titles were cleaned.
    db.with_conn(|c| Ok(c.execute("UPDATE movies SET title = 'Heat [MULTI-SUB]
'", [])?)).unwrap();
    assert_eq!(db.with_conn(|c| local_item(c, t)).unwrap().title, "Heat");
    // The user's own correction is not reinterpreted.
    db.with_conn(|c| correct(c, t, Some("Heat (Redux)"), None)).unwrap();
    assert_eq!(db.with_conn(|c| local_item(c, t)).unwrap().title, "Heat (Redux)");
}

#[test]
fn only_source_pages_are_opened() {
    assert_eq!(source_page("https://www.tvmaze.com/shows/179/the-wire").as_deref(), Some("https://www.tvmaze.com/shows/179/the-wire"));
    assert!(source_page("https://www.wikidata.org/wiki/Q1").is_some());
    assert!(source_page("https://www.themoviedb.org/settings/api").is_some(), "where a TMDB key is made");
    assert!(source_page("https://ffmpeg.org/legal.html").is_some() && source_page("https://mpv.io/").is_some(), "licences (Settings › About)");
    for bad in ["http://www.tvmaze.com/shows/1", "https://evil.example/x", "https://www.tvmaze.com.evil.example/", "https://user@www.tvmaze.com/", "https://www.tvmaze.com:8443/", "file:///C:/x", "javascript:alert(1)"] {
        assert!(source_page(bad).is_none(), "{bad}");
    }
}

#[tokio::test]
async fn with_a_tmdb_key_films_get_ratings_and_wikidata_is_not_asked_again() {
    let f = fixture().await;
    let heat = target(&f.db, "movies", "Heat");
    let cancel = CancellationToken::new();

    // A wrong key is refused by TMDB, and nothing is asked with it.
    let wrong = tmdb::Tmdb { client: f.service.client().clone(), base: f.service.endpoints().tmdb.clone(), key: "ffffffffffffffffffffffffffffffff".into() };
    assert!(matches!(wrong.check(&cancel).await, Err(crate::error::AppError::Unauthorized(_))));
    let right = tmdb::Tmdb { client: f.service.client().clone(), base: f.service.endpoints().tmdb.clone(), key: TMDB_KEY.into() };
    right.check(&cancel).await.unwrap();

    let list = adapters(f.service.client(), f.service.endpoints(), Some(TMDB_KEY));
    assert_eq!(list[0].info().id, tmdb::SERVICE, "asked first: it has ratings");
    f.service.identify(heat, &list, &cancel).await.unwrap();

    let view = f.db.with_conn(|c| item_view(c, heat)).unwrap();
    let rating = view.rating.expect("a rating from TMDB");
    assert_eq!((rating.value, rating.source.as_str()), (7.9, "TMDB"));
    assert_eq!(view.genres, ["Crime", "Drama"]);
    assert_eq!(f.server.hits("/w/api.php"), 0, "identified by TMDB: Wikidata is not asked");
    let skipped: String = f
        .db
        .with_conn(|c| Ok(c.query_row("SELECT outcome FROM metadata_attempts WHERE service = 'wikidata' AND movie_id = ?1", [heat.column().1], |r| r.get(0))?))
        .unwrap();
    assert!(skipped.starts_with("skipped"), "and is not picked again by the background pass: {skipped}");
}
