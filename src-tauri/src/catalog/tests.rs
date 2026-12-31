//! Catalog behaviour: identity sharing across providers, refresh semantics,
//! pagination, search, transactional rollback, and user-data preservation.

use rusqlite::{params, Connection};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::query;
use super::write::replace_playlist;
use super::*;
use super::ClassSource;
use crate::connections::{self, MemoryVault, ProviderInput, ProviderKind};
use crate::db::{self, Database};
use crate::ids::{MovieId, PlaylistId};
use crate::userdata::{self, FavoriteTarget, ProgressTarget};

fn playlist(db: &Database, name: &str) -> PlaylistId {
    let vault = MemoryVault::default();
    let input = ProviderInput { kind: ProviderKind::M3u, name: name.into(), config: json!({"path": "C:/x.m3u"}), secret: None };
    db.with_conn(|c| connections::create(c, &vault, &input)).unwrap().playlists[0].id.clone()
}

fn channel(id: &str, name: &str, group: &str) -> ChannelIn {
    ChannelIn {
        source_id: id.into(),
        name: name.into(),
        number: None,
        category: Some(group.into()),
        logo: None,
        epg_id: None,
        catchup_days: 0,
        locator: json!({"type": "url", "url": format!("http://h/{id}.ts")}),
        raw: json!({"id": id, "name": name}),
        class_source: ClassSource::Default,
    }
}

fn movie(id: &str, title: &str) -> MovieIn {
    MovieIn {
        source_id: id.into(),
        title: title.into(),
        year: None,
        category: Some("Films".into()),
        poster: None,
        overview: None,
        rating: Some(7.0),
        runtime_min: None,
        added_at: Some(1_700_000_000),
        container: Some("mkv".into()),
        locator: json!({"type": "xtream", "kind": "movie", "id": id}),
        raw: json!({"stream_id": id}),
        class_source: ClassSource::Default,
    }
}

fn batch() -> CatalogBatch {
    CatalogBatch {
        categories: vec![
            CategoryIn { kind: ContentKind::Live, source_id: "News".into(), name: "News".into() },
            CategoryIn { kind: ContentKind::Movie, source_id: "Films".into(), name: "Films".into() },
            CategoryIn { kind: ContentKind::Series, source_id: "Shows".into(), name: "Shows".into() },
        ],
        channels: vec![channel("1", "FR: TF1 HD", "News"), channel("2", "France 2", "News"), channel("2", "France 2 dup", "News")],
        movies: vec![movie("m1", "Amélie (2001)"), movie("m2", "Heat")],
        series: vec![SeriesIn {
            source_id: "s1".into(),
            title: "The Office".into(),
            year: Some(2005),
            category: Some("Shows".into()),
            poster: None,
            overview: None,
            rating: None,
            added_at: None,
            raw: json!({}),
            class_source: ClassSource::Default,
        }],
        episodes: vec![
            EpisodeIn {
                series_source_id: "s1".into(),
                source_id: "e1".into(),
                season: 1,
                number: 1,
                title: "Pilot".into(),
                overview: None,
                air_date: None,
                runtime_min: Some(22),
                still: None,
                container: None,
                locator: json!({"type": "url", "url": "http://h/e1.mkv"}),
                raw: json!({}),
                class_source: ClassSource::Default,
            },
            EpisodeIn {
                series_source_id: "unknown".into(),
                source_id: "e9".into(),
                season: 1,
                number: 9,
                title: "Orphan".into(),
                overview: None,
                air_date: None,
                runtime_min: None,
                still: None,
                container: None,
                locator: json!({"type": "url", "url": "http://h/e9.mkv"}),
                raw: json!({}),
                class_source: ClassSource::Default,
            },
        ],
        ..CatalogBatch::default()
    }
}

fn count(c: &Connection, table: &str) -> i64 {
    c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

#[test]
fn import_counts_duplicates_and_skips() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    let s = db.with_conn(|c| replace_playlist(c, &p, &batch(), None)).unwrap();
    assert_eq!((s.channels, s.movies, s.series, s.episodes, s.categories), (2, 2, 1, 1, 3));
    assert_eq!(s.duplicates, 1, "repeated provider id is counted, not stored twice");
    assert_eq!(s.skipped, 1, "episode of an unknown series is skipped");
    db.with_conn(|c| {
        assert_eq!(count(c, "channel_variants"), 2);
        // Provider-original ids and raw records are preserved on the variant.
        let (src, raw): (String, String) =
            c.query_row("SELECT source_id, raw FROM channel_variants WHERE name = 'FR: TF1 HD'", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        assert_eq!(src, "1");
        assert!(raw.contains("TF1"));
        let quality: Option<String> = c.query_row("SELECT quality FROM channel_variants WHERE source_id = '1'", [], |r| r.get(0))?;
        assert_eq!(quality.as_deref(), Some("HD"));
        // Year parsed out of the title onto the normalized movie.
        let (title, year): (String, Option<i32>) =
            c.query_row("SELECT title, year FROM movies WHERE title LIKE 'Am%'", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        assert_eq!((title.as_str(), year), ("Amélie", Some(2001)));
        Ok(())
    })
    .unwrap();
}

#[test]
fn two_providers_share_normalized_identities() {
    let db = Database::open_in_memory().unwrap();
    let a = playlist(&db, "A");
    let b = playlist(&db, "B");
    db.with_conn(|c| replace_playlist(c, &a, &batch(), None)).unwrap();
    let mut other = CatalogBatch::default();
    other.channels.push(channel("tf1-uhd", "FR: TF1 4K", "x"));
    other.movies.push(movie("x9", "AMELIE (2001)"));
    db.with_conn(|c| replace_playlist(c, &b, &other, None)).unwrap();
    db.with_conn(|c| {
        assert_eq!(count(c, "channels"), 2, "FR: TF1 HD and FR: TF1 4K are one channel");
        assert_eq!(count(c, "channel_variants"), 3);
        assert_eq!(count(c, "movies"), 2, "Amélie from both providers is one movie");
        let variants: i64 = c.query_row(
            "SELECT count(*) FROM movie_variants v JOIN movies m ON m.id = v.movie_id WHERE m.title = 'Amélie'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(variants, 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn refresh_replaces_content_but_keeps_user_data() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    db.with_conn(|c| replace_playlist(c, &p, &batch(), None)).unwrap();
    let heat: MovieId = db.with_conn(|c| Ok(c.query_row("SELECT id FROM movies WHERE title = 'Heat'", [], |r| r.get(0))?)).unwrap();
    db.with_conn(|c| userdata::toggle_favorite(c, FavoriteTarget::Movie(heat))).unwrap();
    db.with_conn(|c| userdata::set_progress(c, ProgressTarget::Movie(heat), 60_000, Some(6_000_000))).unwrap();

    // The provider drops Heat and everything else.
    let s = db.with_conn(|c| replace_playlist(c, &p, &CatalogBatch::default(), None)).unwrap();
    assert_eq!(s, ImportSummary::default());
    db.with_conn(|c| {
        assert_eq!(count(c, "channel_variants"), 0);
        assert_eq!(count(c, "channels"), 0, "unreferenced channels are purged");
        assert_eq!(count(c, "movies"), 1, "Heat survives: it is a favorite with progress");
        assert!(userdata::progress(c, ProgressTarget::Movie(heat))?.is_some());
        Ok(())
    })
    .unwrap();

    // When it comes back, the favorite and progress reattach automatically.
    db.with_conn(|c| replace_playlist(c, &p, &batch(), None)).unwrap();
    let page = db
        .with_conn(|c| query::movies(c, &PageQuery::new(p.clone())))
        .unwrap();
    let back = page.items.iter().find(|m| m.title == "Heat").unwrap();
    assert_eq!(back.movie_id, heat);
    assert!(back.favorite);
    assert!((back.progress.unwrap() - 0.01).abs() < 1e-9);
}

#[test]
fn cancelled_import_rolls_back_completely() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    db.with_conn(|c| replace_playlist(c, &p, &batch(), None)).unwrap();
    let big = CatalogBatch {
        channels: (0..2000).map(|i| channel(&i.to_string(), &format!("Channel {i}"), "x")).collect(),
        ..CatalogBatch::default()
    };
    let token = CancellationToken::new();
    token.cancel();
    let res = db.with_conn(|c| replace_playlist(c, &p, &big, Some(&token)));
    assert!(matches!(res, Err(AppError::Cancelled)));
    db.with_conn(|c| {
        assert_eq!(count(c, "channel_variants"), 2, "previous content is untouched");
        assert_eq!(count(c, "movie_variants"), 2);
        Ok(())
    })
    .unwrap();
}

/// A cancelled refresh restores the previous state: "ok" stays ok, an incomplete catalog stays flagged.
#[test]
fn cancelled_refresh_keeps_the_previous_sync_state() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    db.with_conn(|c| replace_playlist(c, &p, &batch(), None)).unwrap();
    let status = |db: &Database| -> (String, Option<String>) {
        db.with_conn(|c| Ok(c.query_row("SELECT sync_status, sync_error FROM playlists WHERE id = ?1", [&p], |r| Ok((r.get(0)?, r.get(1)?)))?)).unwrap()
    };
    let cancel_refresh = |db: &Database| {
        let session = db.with_conn(|c| write::begin(c, &p)).unwrap();
        assert!(!session.progressive, "a refresh is staged");
        db.with_conn(|c| session.fail(c, &AppError::Cancelled)).unwrap();
    };

    db.with_conn(|c| Ok(c.execute("UPDATE playlists SET sync_status = 'ok', sync_error = NULL WHERE id = ?1", [&p])?)).unwrap();
    cancel_refresh(&db);
    assert_eq!(status(&db).0, "ok");

    let interrupted = "Interrupted: TUNR closed during the import";
    db.with_conn(|c| Ok(c.execute("UPDATE playlists SET sync_status = 'error', sync_error = ?2 WHERE id = ?1", params![&p, interrupted])?)).unwrap();
    cancel_refresh(&db);
    assert_eq!(status(&db), ("error".to_owned(), Some(interrupted.to_owned())));
}

#[test]
fn keyset_pagination_walks_every_row_once() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    let mut b = CatalogBatch::default();
    b.categories.push(CategoryIn { kind: ContentKind::Live, source_id: "x".into(), name: "X".into() });
    b.channels = (0..1234).map(|i| channel(&format!("c{i}"), &format!("Channel {i:04}"), "x")).collect();
    db.with_conn(|c| replace_playlist(c, &p, &b, None)).unwrap();

    let mut seen = Vec::new();
    let mut cursor = None;
    let mut pages = 0;
    loop {
        let q = PageQuery { cursor: cursor.clone(), limit: Some(500), ..PageQuery::new(p.clone()) };
        let page = db.with_conn(|c| query::channels(c, &q)).unwrap();
        pages += 1;
        seen.extend(page.items.into_iter().map(|r| r.name));
        match page.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    assert_eq!(pages, 3);
    assert_eq!(seen.len(), 1234);
    assert_eq!(seen.first().map(String::as_str), Some("Channel 0000"));
    assert_eq!(seen.last().map(String::as_str), Some("Channel 1233"), "playlist order is preserved");
    let mut dedup = seen.clone();
    dedup.dedup();
    assert_eq!(dedup.len(), 1234, "no row is returned twice");

    let cats = db.with_conn(|c| query::categories(c, &p, ContentKind::Live)).unwrap();
    assert_eq!(cats[0].items, 1234);
    let bad = PageQuery { cursor: Some("garbage".into()), ..PageQuery::new(p) };
    assert!(matches!(db.with_conn(|c| query::channels(c, &bad)), Err(AppError::InvalidInput(_))));
}

#[test]
fn search_is_accent_insensitive_prefix_and_injection_safe() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    db.with_conn(|c| replace_playlist(c, &p, &batch(), None)).unwrap();
    db.with_conn(|c| {
        let hits = query::search(c, None, "amel", 10)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, SearchKind::Movie);
        assert_eq!(query::search(c, None, "off", 10)?[0].kind, SearchKind::Series);
        assert_eq!(query::search(c, None, "tf1", 10)?[0].kind, SearchKind::Channel);
        // FTS syntax in user input must not error or match everything.
        assert!(query::search(c, None, "\" OR * NEAR(", 10)?.is_empty());
        assert!(query::search(c, None, "   ", 10)?.is_empty());
        Ok(())
    })
    .unwrap();
}

#[test]
fn search_index_tracks_renames_and_deletes() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    db.with_conn(|c| replace_playlist(c, &p, &batch(), None)).unwrap();
    db.with_conn(|c| {
        c.execute("UPDATE movies SET title = 'Heat Director''s Cut' WHERE title = 'Heat'", [])?;
        assert_eq!(query::search(c, None, "director", 10)?.len(), 1);
        c.execute("DELETE FROM movie_variants", [])?;
        write::purge_orphans(c)?;
        assert!(query::search(c, None, "director", 10)?.is_empty());
        let report = db::integrity_check(c)?;
        assert!(report.ok, "{report:?}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn series_detail_groups_seasons_and_episodes() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    db.with_conn(|c| replace_playlist(c, &p, &batch(), None)).unwrap();
    let page = db
        .with_conn(|c| query::series(c, &PageQuery::new(p.clone())))
        .unwrap();
    let detail = db.with_conn(|c| query::series_detail(c, page.items[0].series_id)).unwrap();
    assert_eq!(detail.seasons.len(), 1);
    assert_eq!(detail.seasons[0].episodes[0].title, "Pilot");
    assert_eq!(detail.seasons[0].episodes[0].variants, 1);
}

#[test]
fn removing_a_provider_cascades_its_content() {
    let db = Database::open_in_memory().unwrap();
    let vault = MemoryVault::default();
    let p = playlist(&db, "A");
    db.with_conn(|c| replace_playlist(c, &p, &batch(), None)).unwrap();
    let provider = db.with_conn(|c| connections::list(c)).unwrap()[0].id.clone();
    db.with_conn(|c| connections::remove(c, &vault, &provider)).unwrap();
    db.with_conn(|c| {
        for t in ["playlists", "categories", "channel_variants", "movie_variants", "series_sources", "episode_variants", "channels", "movies", "series", "episodes"] {
            assert_eq!(count(c, t), 0, "{t} should be empty");
        }
        assert!(db::integrity_check(c)?.ok);
        Ok(())
    })
    .unwrap();
}

#[test]
fn removing_a_provider_hides_it_at_once_and_deletes_its_content_in_steps() {
    let db = Database::open_in_memory().unwrap();
    let vault = MemoryVault::default();
    let keep = playlist(&db, "Keep");
    db.with_conn(|c| replace_playlist(c, &keep, &batch(), None)).unwrap();
    let gone = playlist(&db, "Gone");
    let mut b = batch();
    b.channels = (0..45_000).map(|i| channel(&format!("g{i}"), &format!("Gone channel {i}"), "News")).collect();
    db.with_conn(|c| replace_playlist(c, &gone, &b, None)).unwrap();
    let providers = db.with_conn(|c| connections::list(c)).unwrap();
    let (kept, removed) = (providers.iter().find(|p| p.name == "Keep").unwrap().id.clone(), providers.iter().find(|p| p.name == "Gone").unwrap().id.clone());
    db.with_conn(|c| connections::set_default(c, &removed)).unwrap();

    let started = std::time::Instant::now();
    let playlists = db.with_conn(|c| connections::hide_for_removal(c, &vault, &removed)).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_millis(500), "hiding took {:?}", started.elapsed());
    assert_eq!(playlists, vec![gone.clone()]);
    // Gone from every list at once, the other source became the default, and it can't be changed any more.
    let left = db.with_conn(|c| connections::list(c)).unwrap();
    assert_eq!(left.iter().map(|p| (&p.id, p.is_default)).collect::<Vec<_>>(), vec![(&kept, true)]);
    assert!(db.with_conn(|c| connections::set_enabled(c, &removed, true)).is_err());
    assert!(db.with_conn(|c| connections::hide_for_removal(c, &vault, &removed)).is_err());
    // Its content is still there, but no longer in the library.
    assert!(db.with_conn(|c| Ok(count(c, "channel_variants"))).unwrap() > 45_000);

    let mut steps = 0;
    while db.with_conn(connections::purge_removed_step).unwrap() {
        steps += 1;
    }
    assert!(steps > 2, "the content was deleted in one step");
    db.with_conn(|c| {
        let left: i64 = c.query_row("SELECT count(*) FROM providers", [], |r| r.get(0))?;
        assert_eq!(left, 1);
        let gone_rows: i64 = c.query_row("SELECT count(*) FROM channel_variants WHERE playlist_id = ?1", [&gone], |r| r.get(0))?;
        assert_eq!(gone_rows, 0);
        assert_eq!(count(c, "search_index"), count(c, "channels") + count(c, "movies") + count(c, "series"));
        assert!(db::integrity_check(c)?.ok);
        Ok(())
    })
    .unwrap();
}

/// Regression: the search triggers deleted by UNINDEXED FTS columns, so every removed
/// channel scanned the whole index and removing a large source took minutes.
#[test]
fn removing_a_large_provider_is_fast_and_keeps_search_consistent() {
    let db = Database::open_in_memory().unwrap();
    let vault = MemoryVault::default();
    let keep = playlist(&db, "Keep");
    db.with_conn(|c| replace_playlist(c, &keep, &batch(), None)).unwrap();
    let big = playlist(&db, "Big");
    let mut b = batch();
    b.channels = (0..30_000).map(|i| channel(&format!("b{i}"), &format!("Bulk channel {i}"), "News")).collect();
    db.with_conn(|c| replace_playlist(c, &big, &b, None)).unwrap();
    let provider = db.with_conn(|c| connections::list(c)).unwrap().into_iter().find(|p| p.name == "Big").unwrap().id;

    let started = std::time::Instant::now();
    db.with_conn(|c| connections::remove(c, &vault, &provider)).unwrap();
    let took = started.elapsed();
    // Before the fix this was ~quadratic (tens of seconds here); now it is a b-tree delete per row.
    assert!(took < std::time::Duration::from_secs(10), "removal took {took:?}");

    db.with_conn(|c| {
        assert_eq!(count(c, "search_index"), count(c, "channels") + count(c, "movies") + count(c, "series"));
        let bulk: i64 = c.query_row("SELECT count(*) FROM search_index WHERE search_index MATCH 'bulk'", [], |r| r.get(0))?;
        assert_eq!(bulk, 0);
        let kept: i64 = c.query_row("SELECT count(*) FROM search_index WHERE search_index MATCH 'heat'", [], |r| r.get(0))?;
        assert_eq!(kept, 1);
        assert!(db::integrity_check(c)?.ok);
        Ok(())
    })
    .unwrap();
}

#[test]
fn schema_constraints_reject_bad_rows() {
    let db = Database::open_in_memory().unwrap();
    db.with_conn(|c| {
        // A favorite must point at exactly one item.
        assert!(c.execute("INSERT INTO favorites (channel_id, movie_id) VALUES (NULL, NULL)", []).is_err());
        // Foreign keys are enforced.
        assert!(c.execute("INSERT INTO favorites (movie_id) VALUES (999)", []).is_err());
        // Programmes must end after they start; raw records must be JSON.
        assert!(c.execute("INSERT INTO epg_programs (epg_channel, start_ms, end_ms, title) VALUES ('x', 10, 5, 't')", []).is_err());
        assert!(c
            .execute(
                "INSERT INTO providers (id, kind, name) VALUES ('p', 'm3u', 'n')",
                [],
            )
            .is_ok());
        assert!(c.execute("INSERT INTO providers (id, kind, name) VALUES ('q', 'ftp', 'n')", []).is_err());
        assert!(c
            .execute("INSERT INTO providers (id, kind, name, is_default) VALUES (?1, 'm3u', 'a', 1), (?2, 'm3u', 'b', 1)", params!["a", "b"])
            .is_err(), "only one default provider");
        Ok(())
    })
    .unwrap();
}

fn visible_channels(db: &Database, p: &PlaylistId) -> usize {
    db.with_conn(|c| query::channels(c, &PageQuery { limit: Some(1000), ..PageQuery::new(p.clone()) })).unwrap().items.len()
}

fn channels_batch(prefix: &str, n: usize) -> CatalogBatch {
    CatalogBatch { channels: (0..n).map(|i| channel(&format!("{prefix}{i}"), &format!("{prefix} Channel {i}"), "x")).collect(), ..CatalogBatch::default() }
}

#[test]
fn first_import_is_visible_batch_by_batch() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    let mut s = db.with_conn(|c| write::begin(c, &p)).unwrap();
    assert!(s.progressive);
    db.with_conn(|c| s.write(c, &channels_batch("a", 10), None)).unwrap();
    assert_eq!(visible_channels(&db, &p), 10, "committed batch is readable before the import finishes");
    db.with_conn(|c| s.write(c, &channels_batch("b", 5), None)).unwrap();
    assert_eq!(visible_channels(&db, &p), 15);
    db.with_conn(|c| s.publish(c, "m3u").map(|_| ())).unwrap();
    assert_eq!(visible_channels(&db, &p), 15);
}

#[test]
fn refresh_is_invisible_until_published_then_atomic() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    db.with_conn(|c| write::replace_playlist(c, &p, &channels_batch("old", 7), None)).unwrap();
    let mut s = db.with_conn(|c| write::begin(c, &p)).unwrap();
    assert!(!s.progressive);
    db.with_conn(|c| s.write(c, &channels_batch("new", 3), None)).unwrap();
    assert_eq!(visible_channels(&db, &p), 7, "readers still see the previous complete catalog");
    db.with_conn(|c| s.publish(c, "m3u").map(|_| ())).unwrap();
    assert_eq!(visible_channels(&db, &p), 3, "switched in one step");
    db.with_conn(|c| {
        assert_eq!(count(c, "channel_variants"), 3, "old generation removed");
        assert!(db::integrity_check(c)?.ok);
        Ok(())
    })
    .unwrap();
}

#[test]
fn failed_refresh_keeps_previous_catalog_and_cleans_staging() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    db.with_conn(|c| write::replace_playlist(c, &p, &channels_batch("old", 4), None)).unwrap();
    let mut s = db.with_conn(|c| write::begin(c, &p)).unwrap();
    db.with_conn(|c| s.write(c, &channels_batch("new", 9), None)).unwrap();
    db.with_conn(|c| s.fail(c, &AppError::Provider("server answered 503".into()))).unwrap();
    assert_eq!(visible_channels(&db, &p), 4);
    db.with_conn(|c| {
        assert_eq!(count(c, "channel_variants"), 4, "staging rows removed");
        let (status, err): (String, Option<String>) =
            c.query_row("SELECT sync_status, sync_error FROM playlists", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        assert_eq!(status, "error");
        assert!(err.unwrap().contains("503"));
        Ok(())
    })
    .unwrap();
}

#[test]
fn interrupted_import_is_recovered_at_startup() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    db.with_conn(|c| write::replace_playlist(c, &p, &channels_batch("old", 2), None)).unwrap();
    let mut s = db.with_conn(|c| write::begin(c, &p)).unwrap();
    db.with_conn(|c| s.write(c, &channels_batch("new", 6), None)).unwrap();
    drop(s); // simulated crash: neither publish nor fail ran
    assert!(db.with_conn(|c| write::begin(c, &p)).is_err(), "a stuck import blocks a second one until recovered");
    assert_eq!(db.with_conn(write::recover).unwrap(), 1);
    assert_eq!(visible_channels(&db, &p), 2);
    db.with_conn(|c| {
        assert_eq!(count(c, "channel_variants"), 2, "no orphaned staging rows");
        Ok(())
    })
    .unwrap();
    db.with_conn(|c| write::replace_playlist(c, &p, &channels_batch("again", 1), None)).unwrap();
    assert_eq!(visible_channels(&db, &p), 1);
}

#[test]
fn sort_orders_and_text_filter_page_consistently() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    let mut b = CatalogBatch::default();
    for (i, t) in ["Zulu", "alpha", "Mike", "Bravo", "Échelon"].iter().enumerate() {
        let mut m = movie(&format!("m{i}"), t);
        m.added_at = Some(1000 + i as i64);
        b.movies.push(m);
    }
    db.with_conn(|c| write::replace_playlist(c, &p, &b, None)).unwrap();
    let titles = |sort, limit| {
        let mut out = Vec::new();
        let mut cursor = None;
        loop {
            let q = PageQuery { sort: Some(sort), cursor: cursor.clone(), limit: Some(limit), ..PageQuery::new(p.clone()) };
            let page = db.with_conn(|c| query::movies(c, &q)).unwrap();
            out.extend(page.items.into_iter().map(|m| m.title));
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        out
    };
    assert_eq!(titles(SortOrder::Title, 2), ["alpha", "Bravo", "Échelon", "Mike", "Zulu"], "accent-folded, case-insensitive");
    assert_eq!(titles(SortOrder::Recent, 2), ["Échelon", "Bravo", "Mike", "alpha", "Zulu"]);
    let q = PageQuery { search: Some("ech".into()), ..PageQuery::new(p.clone()) };
    assert_eq!(db.with_conn(|c| query::movies(c, &q)).unwrap().items.len(), 1);
    let mismatched = PageQuery { sort: Some(SortOrder::Title), cursor: Some("i:3:4".into()), ..PageQuery::new(p) };
    assert!(db.with_conn(|c| query::movies(c, &mismatched)).is_err());
}

/* ---------------------------------------------------------------- stage 07 */

fn ep(series: &str, id: &str, season: i32, number: i32, title: &str) -> EpisodeIn {
    EpisodeIn {
        series_source_id: series.into(),
        source_id: id.into(),
        season,
        number,
        title: title.into(),
        overview: None,
        air_date: None,
        runtime_min: None,
        still: None,
        container: Some("mkv".into()),
        locator: json!({"type": "url", "url": format!("http://h/{id}.mkv")}),
        raw: json!({}),
        class_source: ClassSource::Default,
    }
}

fn show(id: &str, title: &str, episodes: Vec<EpisodeIn>) -> CatalogBatch {
    CatalogBatch {
        series: vec![SeriesIn {
            source_id: id.into(),
            title: title.into(),
            year: Some(2010),
            category: None,
            poster: None,
            overview: None,
            rating: None,
            added_at: None,
            raw: json!({}),
            class_source: ClassSource::Default,
        }],
        episodes,
        ..CatalogBatch::default()
    }
}

fn series_id(c: &Connection) -> crate::ids::SeriesId {
    crate::ids::SeriesId(c.query_row("SELECT id FROM series", [], |r| r.get(0)).unwrap())
}

fn episode_id(c: &Connection, source: &str) -> crate::ids::EpisodeId {
    crate::ids::EpisodeId(
        c.query_row("SELECT episode_id FROM episode_variants WHERE source_id = ?1", [source], |r| r.get(0)).unwrap(),
    )
}

#[test]
fn year_less_titles_merge_only_within_one_source() {
    let db = Database::open_in_memory().unwrap();
    let a = playlist(&db, "A");
    let b = playlist(&db, "B");
    let one = CatalogBatch { movies: vec![movie("h1", "Heat"), movie("h2", "Heat [4K]")], ..CatalogBatch::default() };
    let two = CatalogBatch { movies: vec![movie("h9", "HEAT")], ..CatalogBatch::default() };
    db.with_conn(|c| replace_playlist(c, &a, &one, None)).unwrap();
    db.with_conn(|c| replace_playlist(c, &b, &two, None)).unwrap();
    db.with_conn(|c| {
        assert_eq!(count(c, "movies"), 2, "no year: the other source's Heat is not assumed to be the same film");
        assert_eq!(count(c, "movie_variants"), 3);
        Ok(())
    })
    .unwrap();
}

#[test]
fn missing_and_clashing_episode_numbers_are_normalized_and_stable() {
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    let eps = vec![
        ep("s", "a", 1, 1, "One"),
        ep("s", "b", 1, 1, "Also numbered one"),
        ep("s", "c", 1, 0, "No number"),
        ep("s", "d", 1, 2, "Two"),
    ];
    db.with_conn(|c| replace_playlist(c, &p, &show("s", "Clash", eps.clone()), None)).unwrap();
    let numbers = |db: &Database| {
        db.with_conn(|c| {
            let mut st = c.prepare("SELECT v.source_id, e.number FROM episode_variants v JOIN episodes e ON e.id = v.episode_id ORDER BY v.source_id")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .unwrap()
    };
    let first = numbers(&db);
    let distinct: std::collections::HashSet<i64> = first.iter().map(|(_, n)| *n).collect();
    assert_eq!(distinct.len(), 4, "four episodes stay four episodes: {first:?}");
    assert_eq!(first[0], ("a".into(), 1));
    assert_eq!(first[3], ("d".into(), 2));
    // A refresh with the same listing keeps every number (progress stays attached).
    db.with_conn(|c| replace_playlist(c, &p, &show("s", "Clash", eps), None)).unwrap();
    assert_eq!(numbers(&db), first);
    db.with_conn(|c| {
        assert_eq!(count(c, "episodes"), 4);
        Ok(())
    })
    .unwrap();
}

#[test]
fn next_episode_up_next_resume_and_continue_watching() {
    use super::library::ItemKind;
    use super::media;
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    let eps = vec![
        ep("s", "s0e1", 0, 1, "Special"),
        ep("s", "s2e1", 2, 1, "Two-one"),
        ep("s", "s1e2", 1, 2, "One-two"),
        ep("s", "s1e1", 1, 1, "One-one"),
    ];
    db.with_conn(|c| replace_playlist(c, &p, &show("s", "Order", eps), None)).unwrap();
    db.with_conn(|c| {
        let s = series_id(c);
        // Viewing order: S1E1, S1E2, S2E1, then specials.
        let up = media::series_up_next(c, s)?.unwrap();
        assert_eq!((up.season, up.number, up.reason), (1, 1, media::UpNextReason::Start));
        let next = media::next_episode(c, episode_id(c, "s1e2"))?.unwrap();
        assert_eq!((next.season, next.number), (2, 1));
        let after = media::next_episode(c, episode_id(c, "s2e1"))?.unwrap();
        assert_eq!((after.season, after.number), (0, 1), "specials come last");
        assert!(media::next_episode(c, episode_id(c, "s0e1"))?.is_none());

        // Half-watched S1E1: resume it, offered in Continue Watching.
        let e11 = episode_id(c, "s1e1");
        userdata::set_progress(c, ProgressTarget::Episode(e11), 600_000, Some(1_200_000))?;
        let up = media::series_up_next(c, s)?.unwrap();
        assert_eq!((up.number, up.reason), (1, media::UpNextReason::Resume));
        assert_eq!(up.resume.map(|r| r.position_ms), Some(600_000));
        let start = media::resume_start(c, super::library::ItemRef { kind: ItemKind::Episode, id: e11.0 })?;
        assert_eq!(start, Some(600.0));
        let cont = media::continue_watching(c, Some(ItemKind::Episode), 10)?;
        assert_eq!(cont.len(), 1);
        assert_eq!(cont[0].title, "Order");
        assert_eq!(cont[0].subtitle.as_deref(), Some("S1 · E1 · One-one"));
        assert_eq!(cont[0].progress, Some(0.5));
        assert!(media::continue_watching(c, Some(ItemKind::Movie), 10)?.is_empty());

        // Finished: up next moves on, no resume point, gone from Continue Watching.
        userdata::set_progress(c, ProgressTarget::Episode(e11), 1_190_000, Some(1_200_000))?;
        let up = media::series_up_next(c, s)?.unwrap();
        assert_eq!((up.season, up.number, up.reason), (1, 2, media::UpNextReason::Next));
        assert_eq!(media::resume_start(c, super::library::ItemRef { kind: ItemKind::Episode, id: e11.0 })?, None);
        assert!(media::continue_watching(c, None, 10)?.is_empty());
        Ok(())
    })
    .unwrap();
}

#[test]
fn movie_page_lists_every_version_with_its_stated_format() {
    use super::media;
    let db = Database::open_in_memory().unwrap();
    let a = playlist(&db, "A");
    let b = playlist(&db, "B");
    let one = CatalogBatch { movies: vec![movie("m1", "Arrival (2016)")], ..CatalogBatch::default() };
    let mut two = CatalogBatch::default();
    let mut m = movie("m2", "FR: Arrival (2016) 4K");
    m.container = Some("mp4".into());
    two.movies = vec![m];
    db.with_conn(|c| replace_playlist(c, &a, &one, None)).unwrap();
    db.with_conn(|c| replace_playlist(c, &b, &two, None)).unwrap();
    db.with_conn(|c| {
        assert_eq!(count(c, "movies"), 1, "same title and year: one movie");
        let id = MovieId(c.query_row("SELECT id FROM movies", [], |r| r.get(0))?);
        let page = media::movie_page(c, id)?;
        assert_eq!(page.versions.len(), 2);
        let mut formats: Vec<_> = page.versions.iter().map(|v| v.container.clone()).collect();
        formats.sort();
        assert_eq!(formats, vec![Some("mkv".to_owned()), Some("mp4".to_owned())]);
        let mut sources: Vec<_> = page.versions.iter().map(|v| v.source.as_str()).collect();
        sources.sort_unstable();
        assert_eq!(sources, vec!["A", "B"]);
        // Nothing the sources did not give is filled in.
        assert!(page.genres.is_empty() && page.cast.is_empty() && page.director.is_none() && page.backdrop.is_none());
        assert!(page.resume.is_none());
        userdata::set_progress(c, ProgressTarget::Movie(id), 30_000, None)?;
        assert_eq!(media::movie_page(c, id)?.resume.map(|r| r.position_ms), Some(30_000));
        Ok(())
    })
    .unwrap();
}

/* ---------------------------------------------------------------- stage 08 */

fn shows(n: usize) -> Vec<SeriesIn> {
    (0..n)
        .map(|i| SeriesIn {
            source_id: format!("s{i}"),
            title: format!("Show {i}"),
            year: Some(2000 + i as i32),
            category: None,
            poster: None,
            overview: None,
            rating: Some(9.9),
            added_at: Some(1_700_000_000 + i as i64),
            raw: json!({}),
            class_source: ClassSource::Default,
        })
        .collect()
}

#[test]
fn discover_is_built_only_from_real_library_data() {
    use crate::metadata::matcher::MatchStatus;
    use super::discover::discover;
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    // Empty library: no collections at all, nothing invented.
    assert!(db.with_conn(|c| discover(c)).unwrap().is_empty());

    let mut b = CatalogBatch { series: shows(8), ..CatalogBatch::default() };
    b.movies = (0..6).map(|i| movie(&format!("m{i}"), &format!("Film {i} (199{i})"))).collect();
    db.with_conn(|c| replace_playlist(c, &p, &b, None)).unwrap();
    db.with_conn(|c| {
        // Genres as the source states them, for the movies.
        c.execute("UPDATE movies SET genres = 'Drama, Crime'", [])?;
        let series: Vec<i64> = c.prepare("SELECT id FROM series ORDER BY id")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        // TVmaze ratings on verified matches for six shows; one more only suggested.
        for (i, id) in series.iter().enumerate() {
            let status = if i == 7 { MatchStatus::Candidate } else { MatchStatus::Matched };
            if i == 6 {
                continue;
            }
            let data = json!({"service": "tvmaze", "externalId": format!("{i}"), "kind": "series", "title": format!("Show {i}"), "alternates": [],
                "year": 2000 + i, "language": null, "ids": [], "rating": {"value": 8.0 + i as f64 / 10.0, "scale": 10.0}, "genres": ["Drama"],
                "overview": null, "poster": format!("https://static.tvmaze.com/{i}.jpg"), "posterLarge": null, "url": null});
            c.execute(
                "INSERT INTO metadata_matches (series_id, service, external_id, confidence, status, data) VALUES (?1, 'tvmaze', ?2, 0.95, ?3, ?4)",
                rusqlite::params![id, i.to_string(), status.as_str(), data.to_string()],
            )?;
        }
        let m0: i64 = c.query_row("SELECT id FROM movies WHERE title = 'Film 0'", [], |r| r.get(0))?;
        userdata::set_progress(c, ProgressTarget::Movie(MovieId(m0)), 600_000, Some(6_000_000))?;
        userdata::record_start(c, userdata::PlayTarget::Movie(MovieId(m0)), 10)?;
        Ok(())
    })
    .unwrap();

    let cols = db.with_conn(|c| discover(c)).unwrap();
    let ids: Vec<&str> = cols.iter().map(|c| c.id.as_str()).collect();
    assert!(ids.contains(&"continue"), "{ids:?}");
    assert!(ids.contains(&"recent-movies") && ids.contains(&"recent-series"));
    assert!(ids.iter().any(|i| i.starts_with("because-movies")), "{ids:?}");
    assert!(ids.contains(&"genre-movies-drama") && ids.contains(&"genre-series-drama"));
    assert!(!ids.iter().any(|i| i.contains("trend")), "no trend data, no trending row");
    // The banner: the resume point first, with what the source says about it,
    // then rated titles that have artwork.
    let hero = cols.iter().find(|c| c.id == "featured").unwrap();
    assert_eq!(hero.layout, super::discover::RowLayout::Hero);
    assert_eq!(hero.items[0].title, "Film 0");
    assert_eq!(hero.items[0].genres, ["Drama", "Crime"]);
    assert_eq!(hero.items[0].source.as_deref(), Some("A"));
    assert!(hero.items.len() <= 5 && hero.items[1..].iter().all(|i| i.poster.is_some() || i.backdrop.is_some()));
    let set = cols.iter().find(|c| c.id == "genre-movies-drama").unwrap();
    assert_eq!(set.layout, super::discover::RowLayout::Set);
    assert!(set.subtitle.starts_with("6 titles"), "{}", set.subtitle);
    // Every title of a set, a page at a time, in the set's order.
    let page = |offset| db.with_conn(|c| super::discover::genre_page(c, "genre-movies-drama", offset, 4)).unwrap();
    let (first, rest) = (page(0), page(4));
    assert_eq!((first.items.len(), first.more, rest.items.len(), rest.more), (4, true, 2, false));
    assert_eq!(first.items[0].title, set.items[0].title);
    let all: std::collections::HashSet<String> = first.items.iter().chain(&rest.items).map(|i| i.title.clone()).collect();
    assert_eq!(all.len(), 6);
    assert_eq!(db.with_conn(|c| super::discover::genre_page(c, "genre-series-drama", 0, 100)).unwrap().items.len(), 6, "verified matches only");
    assert!(db.with_conn(|c| super::discover::genre_page(c, "featured", 0, 4)).is_err());

    let because = cols.iter().find(|c| c.id.starts_with("because")).unwrap();
    assert_eq!(because.title, "Because you watched Film 0");
    assert!(because.items.iter().all(|i| i.title != "Film 0"), "the watched title is not recommended back");
    assert!(because.subtitle.contains("your sources"));

    // Highly rated: six verified TVmaze ratings; the suggested match and the
    // provider's own 9.9 ratings do not count.
    let rated = cols.iter().find(|c| c.id == "top-rated").unwrap();
    assert_eq!(rated.layout, super::discover::RowLayout::Ranked);
    assert_eq!(rated.items.len(), 6);
    assert_eq!(rated.items[0].rating.as_ref().map(|r| (r.value, r.source.as_str())), Some((8.5, "TVmaze")));
    assert!(rated.attribution.as_deref().unwrap().contains("TVmaze"));
    // Cards never show a provider rating, and use the TVmaze poster only when verified.
    let recent = cols.iter().find(|c| c.id == "recent-series").unwrap();
    for item in &recent.items {
        assert!(item.rating.as_ref().is_none_or(|r| r.source == "TVmaze"));
        let n: usize = item.title.trim_start_matches("Show ").parse().unwrap();
        assert_eq!(item.poster.is_some(), n < 6, "{}: poster only from a verified match", item.title);
    }

    // TMDB's rating counts before TVmaze's, not the higher of the two: show 0
    // (TVmaze 8.0, TMDB 9.9) leads, show 5 (TVmaze 8.5, TMDB 6.0) comes last.
    db.with_conn(|c| {
        let series: Vec<i64> = c.prepare("SELECT id FROM series ORDER BY id")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        for (i, value) in [(0usize, 9.9), (5, 6.0)] {
            let data = json!({"service": "tmdb", "externalId": format!("t{i}"), "kind": "series", "title": format!("Show {i}"), "alternates": [],
                "year": 2000 + i, "language": null, "ids": [], "rating": {"value": value, "scale": 10.0}, "genres": ["Drama"],
                "overview": null, "poster": null, "posterLarge": null, "url": null});
            c.execute(
                "INSERT INTO metadata_matches (series_id, service, external_id, confidence, status, data) VALUES (?1, 'tmdb', ?2, 0.95, 'matched', ?3)",
                rusqlite::params![series[i], format!("t{i}"), data.to_string()],
            )?;
        }
        Ok(())
    })
    .unwrap();
    let cols = db.with_conn(|c| discover(c)).unwrap();
    let top: Vec<String> = cols.iter().find(|c| c.id == "top-rated").unwrap().items.iter().map(|i| i.title.clone()).collect();
    assert_eq!(top.first().map(String::as_str), Some("Show 0"), "{top:?}");
    assert_eq!(top.last().map(String::as_str), Some("Show 5"), "{top:?}");
    let first = cols.iter().find(|c| c.id == "top-rated").unwrap().items[0].clone();
    let page = db.with_conn(|c| crate::metadata::item_view(c, crate::metadata::MetaTarget::Series(crate::ids::SeriesId(first.id)))).unwrap();
    let shown = page.rating.unwrap();
    assert_eq!((shown.value, shown.source.as_str()), (9.9, "TMDB"), "its page shows the same rating");
}

#[test]
fn unmatched_guide_channels_are_listed_with_unambiguous_suggestions() {
    use super::guide;
    let db = Database::open_in_memory().unwrap();
    let p = playlist(&db, "A");
    let with_epg = |id: &str, name: &str, epg: Option<&str>| ChannelIn { epg_id: epg.map(Into::into), ..channel(id, name, "x") };
    let batch = CatalogBatch {
        channels: vec![
            with_epg("1", "UK: BBC One HD", Some("bbc1.uk")),
            with_epg("2", "ITV", Some("itv.uk")),
            with_epg("3", "Sky News", None),
            with_epg("4", "Local TV", None),
        ],
        ..CatalogBatch::default()
    };
    let mut s = db.with_conn(|c| write::begin(c, &p)).unwrap();
    db.with_conn(|c| s.write(c, &batch, None)).unwrap();
    db.with_conn(|c| s.publish(c, "m3u").map(|_| ())).unwrap();

    let before = db.with_conn(|c| guide::unmatched_channels(c, 100)).unwrap();
    assert_eq!((before.total, before.guide_channels), (4, 0), "no guide read yet: nothing is matched");

    db.with_conn(|c| {
        for (id, name) in [("bbcone.uk", "BBC One"), ("itv.uk", "ITV"), ("skynews.uk", "Sky News"), ("skynews.de", "Sky News")] {
            c.execute("INSERT INTO epg_channels (playlist_id, epg_channel, display_name) VALUES (?1, ?2, ?3)", params![p.as_str(), id, name])?;
        }
        Ok(())
    })
    .unwrap();
    let list = db.with_conn(|c| guide::unmatched_channels(c, 100)).unwrap();
    let names: Vec<&str> = list.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["UK: BBC One HD", "Local TV", "Sky News"], "ITV's id is listed; in the library's name order (tags ignored)");
    assert_eq!((list.total, list.guide_channels), (3, 4));
    let by = |n: &str| list.items.iter().find(|i| i.name == n).unwrap();
    assert_eq!(by("UK: BBC One HD").epg_id.as_deref(), Some("bbc1.uk"));
    assert_eq!(by("UK: BBC One HD").suggestion.as_ref().map(|g| g.epg_channel.as_str()), Some("bbcone.uk"), "tag and quality ignored");
    assert_eq!(by("Sky News").suggestion, None, "two guide ids share the name: no guess");
    assert_eq!(by("Local TV").suggestion, None);

    // A choice of the user's that no guide lists counts as unmatched; a listed one as matched.
    let itv_id: i64 = db.with_conn(|c| Ok(c.query_row("SELECT id FROM channels WHERE name = 'ITV'", [], |r| r.get(0))?)).unwrap();
    let bbc_id = by("UK: BBC One HD").channel_id;
    db.with_conn(|c| guide::set_mapping(c, crate::ids::ChannelId(itv_id), Some("gone.uk")).map(|_| ())).unwrap();
    db.with_conn(|c| guide::set_mapping(c, crate::ids::ChannelId(bbc_id), Some("BBCONE.UK")).map(|_| ())).unwrap();
    let list = db.with_conn(|c| guide::unmatched_channels(c, 1)).unwrap();
    assert_eq!(list.total, 3, "ITV now unmatched, BBC One matched regardless of case");
    assert_eq!(list.items.len(), 1, "limited");
    let list = db.with_conn(|c| guide::unmatched_channels(c, 100)).unwrap();
    let itv = list.items.iter().find(|i| i.name == "ITV").unwrap();
    assert_eq!((itv.epg_id.as_deref(), itv.mapped), (Some("gone.uk"), true));
}
