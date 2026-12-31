//! Library behaviour: conservative grouping, the active playlist, keyset paging,
//! merged categories, variant preferences and refresh-stable identifiers.

use std::collections::HashSet;

use serde_json::json;

use super::library::{self, ItemKind, ItemRef, LibraryQuery};
use super::query::PlayableRef;
use super::write::replace_playlist;
use super::*;
use crate::connections::{self, MemoryVault, ProviderInput, ProviderKind};
use crate::db::Database;
use crate::ids::PlaylistId;
use crate::settings::{self, AppSettings};

fn source(db: &Database, name: &str) -> PlaylistId {
    let vault = MemoryVault::default();
    let input = ProviderInput { kind: ProviderKind::M3u, name: name.into(), config: json!({"path": "C:/x.m3u"}), secret: None };
    db.with_conn(|c| connections::create(c, &vault, &input)).unwrap().playlists[0].id.clone()
}

fn ch(id: &str, name: &str, group: &str) -> ChannelIn {
    ChannelIn {
        source_id: id.into(),
        name: name.into(),
        number: None,
        category: Some(group.into()),
        logo: None,
        epg_id: None,
        catchup_days: 0,
        locator: json!({"type": "url", "url": format!("http://h/{id}.ts")}),
        raw: json!({}),
        class_source: ClassSource::Default,
    }
}

fn mv(id: &str, title: &str, added: i64) -> MovieIn {
    MovieIn {
        source_id: id.into(),
        title: title.into(),
        year: None,
        category: Some("Films".into()),
        poster: None,
        overview: None,
        rating: None,
        runtime_min: None,
        added_at: Some(added),
        container: None,
        locator: json!({"type": "url", "url": format!("http://h/{id}.mkv")}),
        raw: json!({}),
        class_source: ClassSource::Default,
    }
}

fn load(db: &Database, p: &PlaylistId, channels: Vec<ChannelIn>, movies: Vec<MovieIn>) {
    let batch = CatalogBatch { channels, movies, ..CatalogBatch::default() };
    db.with_conn(|c| replace_playlist(c, p, &batch, None)).unwrap();
}

fn q() -> LibraryQuery {
    LibraryQuery::default()
}

#[test]
fn versions_of_one_channel_group_and_different_countries_do_not() {
    let db = Database::open_in_memory().unwrap();
    let a = source(&db, "A");
    load(
        &db,
        &a,
        vec![ch("1", "FR: TF1 SD", "France"), ch("2", "FR: TF1 FHD", "France"), ch("3", "FR: Canal+ Sport", "Sport"), ch("4", "PL: Canal+ Sport", "Sport")],
        vec![],
    );
    let page = db.with_conn(|c| library::channels(c, &q())).unwrap();
    let names: Vec<&str> = page.items.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["FR: TF1 FHD", "FR: Canal+ Sport", "PL: Canal+ Sport"], "TF1 grouped, Canal+ kept apart");
    let tf1 = &page.items[0];
    assert_eq!((tf1.variants, tf1.quality.as_deref()), (2, Some("FHD")), "the full-HD version plays first");
    assert_eq!(tf1.qualities, ["FHD", "SD"]);
    // Every provider row is preserved.
    let all = db.with_conn(|c| library::variants(c, ItemRef { kind: ItemKind::Channel, id: tf1.channel_id.0 })).unwrap();
    assert_eq!(all.len(), 2);
}

fn provider(db: &Database, name: &str) -> crate::ids::ProviderId {
    db.with_conn(|c| connections::list(c)).unwrap().into_iter().find(|p| p.name == name).unwrap().id
}

#[test]
fn the_library_shows_one_playlist_at_a_time() {
    let db = Database::open_in_memory().unwrap();
    let a = source(&db, "A"); // first source: the default, so the active playlist
    let b = source(&db, "B");
    load(&db, &a, vec![ch("1", "News", "x"), ch("2", "Sport", "x")], vec![mv("m1", "Heat (1995)", 10)]);
    load(&db, &b, vec![ch("9", "Sport", "y"), ch("8", "Music", "y")], vec![mv("n1", "Heat (1995)", 20), mv("n2", "Alien (1979)", 5)]);

    let names = |q: &LibraryQuery| db.with_conn(|c| library::channels(c, q)).unwrap().items.into_iter().map(|c| c.name).collect::<Vec<_>>();
    let titles = || {
        let page = db.with_conn(|c| library::movies(c, &LibraryQuery { sort: Some(SortOrder::Title), ..q() })).unwrap();
        page.items.into_iter().map(|m| (m.title, m.variants)).collect::<Vec<_>>()
    };
    assert_eq!(names(&q()), ["News", "Sport"], "only the active playlist");
    assert_eq!(names(&LibraryQuery { playlist_id: Some(b.clone()), ..q() }), ["Sport", "Music"], "or the one asked for");
    assert_eq!(titles(), [("Heat".to_owned(), 1)]);
    let t = db.with_conn(|c| library::totals(c, None)).unwrap();
    assert_eq!((t.channels, t.movies), (2, 1));

    // Switching makes another playlist the default.
    let b_id = provider(&db, "B");
    db.with_conn(|c| connections::set_default(c, &b_id)).unwrap();
    assert_eq!(names(&q()), ["Sport", "Music"]);
    assert_eq!(titles(), [("Alien".to_owned(), 1), ("Heat".to_owned(), 1)]);
    let recent = db.with_conn(|c| library::movies(c, &LibraryQuery { sort: Some(SortOrder::Recent), ..q() })).unwrap();
    assert_eq!(recent.items[0].title, "Heat");

    // A disabled active playlist hands over to the next enabled one.
    let b_id = provider(&db, "B");
    db.with_conn(|c| connections::set_enabled(c, &b_id, false)).unwrap();
    assert_eq!(names(&q()), ["News", "Sport"]);
}

#[test]
fn every_sort_pages_through_every_item_exactly_once() {
    let db = Database::open_in_memory().unwrap();
    let a = source(&db, "A");
    let b = source(&db, "B");
    let mut chans: Vec<ChannelIn> = (0..230).map(|i| ch(&format!("a{i}"), &format!("Channel {i:03}"), if i % 2 == 0 { "Even" } else { "Odd" })).collect();
    chans.push(ch("dup", "Channel 007 HD", "Odd")); // a second version of 007
    // Dated titles, so the same film from both sources is one item.
    load(&db, &a, chans, (0..150).map(|i| mv(&format!("m{i}"), &format!("Film {i:03} (2001)"), i)).collect());
    load(
        &db,
        &b,
        (200..330).map(|i| ch(&format!("b{i}"), &format!("Channel {i:03}"), "Even")).collect(),
        (100..260).map(|i| mv(&format!("n{i}"), &format!("Film {i:03} (2001)"), 1000 - i)).collect(),
    );

    let walk_channels = |base: LibraryQuery| {
        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let page = db.with_conn(|c| library::channels(c, &LibraryQuery { cursor: cursor.clone(), limit: Some(37), ..base.clone() })).unwrap();
            seen.extend(page.items.iter().map(|c| c.channel_id.0));
            match page.next_cursor {
                Some(n) => cursor = Some(n),
                None => break,
            }
        }
        seen
    };
    // A (active): 230 channels (007 has two versions) and 150 films; B: 130 and 160.
    for (playlist, total) in [(None, 230), (Some(b.clone()), 130)] {
        for sort in [SortOrder::Position, SortOrder::Title] {
            let seen = walk_channels(LibraryQuery { sort: Some(sort), playlist_id: playlist.clone(), ..q() });
            assert_eq!(seen.len(), total, "{sort:?}");
            assert_eq!(seen.iter().collect::<HashSet<_>>().len(), total, "{sort:?}: no duplicates");
        }
    }
    let even = walk_channels(LibraryQuery { category: Some("Even".into()), ..q() });
    assert_eq!(even.len(), 115);

    let walk_movies = |base: LibraryQuery| {
        let (mut seen, mut count, mut cursor) = (HashSet::new(), 0, None);
        loop {
            let page = db.with_conn(|c| library::movies(c, &LibraryQuery { cursor: cursor.clone(), limit: Some(41), ..base.clone() })).unwrap();
            count += page.items.len();
            seen.extend(page.items.iter().map(|m| m.movie_id.0));
            match page.next_cursor {
                Some(n) => cursor = Some(n),
                None => break,
            }
        }
        (count, seen.len())
    };
    for (playlist, total) in [(None, 150), (Some(b.clone()), 160)] {
        for sort in [SortOrder::Position, SortOrder::Title, SortOrder::Recent] {
            assert_eq!(walk_movies(LibraryQuery { sort: Some(sort), playlist_id: playlist.clone(), ..q() }), (total, total), "{sort:?}");
        }
    }
}

#[test]
fn an_item_shows_in_each_category_that_has_a_version() {
    let db = Database::open_in_memory().unwrap();
    let a = source(&db, "A");
    load(&db, &a, vec![ch("1", "TF1 HD", "France"), ch("2", "TF1 SD", "SD channels")], vec![]);
    for (cat, n) in [("France", 1), ("SD channels", 1)] {
        let page = db.with_conn(|c| library::channels(c, &LibraryQuery { category: Some(cat.into()), ..q() })).unwrap();
        assert_eq!(page.items.len(), n, "{cat}");
    }
    let cats = db.with_conn(|c| library::categories(c, None, ContentKind::Live)).unwrap();
    assert_eq!(cats.iter().map(|c| (c.name.as_str(), c.items)).collect::<Vec<_>>(), [("France", 1), ("SD channels", 1)]);
}

#[test]
fn preferences_pick_the_version_and_a_vanished_variant_falls_back() {
    let db = Database::open_in_memory().unwrap();
    let a = source(&db, "A");
    load(&db, &a, vec![], vec![mv("en", "EN: Heat (1995)", 1), mv("fr", "FR: Heat (1995)", 1), mv("multi", "Heat (1995) MULTI", 1)]);
    let movie = db.with_conn(|c| library::movies(c, &q())).unwrap().items[0].movie_id.0;
    let item = ItemRef { kind: ItemKind::Movie, id: movie };
    let langs = |db: &Database| db.with_conn(|c| library::variants(c, item)).unwrap().into_iter().map(|v| v.language.unwrap()).collect::<Vec<_>>();

    let prefs = AppSettings { preferred_language: Some("fr".into()), ..AppSettings::default() };
    db.with_conn(|c| settings::save(c, &prefs)).unwrap();
    assert_eq!(langs(&db), ["fr", "multi", "en"]);

    // A variant id remembered before a refresh is gone afterwards: the item still plays.
    let remembered = db.with_conn(|c| library::variants(c, item)).unwrap()[2].id;
    load(&db, &a, vec![], vec![mv("fr", "FR: Heat (1995)", 1)]);
    let PlayableRef::Movie(v) = db.with_conn(|c| library::resolve(c, item, Some(remembered))).unwrap() else { panic!() };
    assert_ne!(v.0, remembered);
    assert_eq!(db.with_conn(|c| library::movies(c, &q())).unwrap().items[0].movie_id.0, movie, "item id survives the refresh");
}

/// Regression: continuing a film took the best version, not the one it was
/// being watched in (another language).
#[test]
fn an_unfinished_film_goes_on_in_the_version_it_was_played_in() {
    use crate::userdata::{self, PlayTarget, ProgressTarget};
    let db = Database::open_in_memory().unwrap();
    let a = source(&db, "A");
    let films = || vec![mv("en", "EN: Heat (1995) FHD", 1), mv("fr", "FR: Heat (1995) HD", 1), mv("fr2", "FR: Heat (1995) SD", 1)];
    load(&db, &a, vec![], films());
    let movie = db.with_conn(|c| library::movies(c, &q())).unwrap().items[0].movie_id;
    let item = ItemRef { kind: ItemKind::Movie, id: movie.0 };
    let plays = |db: &Database| {
        db.with_conn(|c| {
            let PlayableRef::Movie(v) = library::resolve(c, item, None)? else { panic!() };
            let all = library::variants(c, item)?;
            let v = all.iter().find(|x| x.id == v.0).unwrap();
            Ok(format!("{} {}", v.language.as_deref().unwrap(), v.quality.as_deref().unwrap()))
        })
        .unwrap()
    };
    assert_eq!(plays(&db), "en FHD");
    let progress = |ms| db.with_conn(|c| userdata::set_progress(c, ProgressTarget::Movie(movie), ms, Some(100_000))).unwrap();
    db.with_conn(|c| {
        let sd = library::variants(c, item)?.iter().find(|v| v.quality.as_deref() == Some("SD")).unwrap().id;
        userdata::record_play(c, PlayTarget::Movie(movie), PlayableRef::Movie(crate::ids::MovieVariantId(sd)), 10)
    })
    .unwrap();
    progress(50_000);
    assert_eq!(plays(&db), "fr SD");
    // The source gives its versions other ids: still that one, or one in its language.
    load(&db, &a, vec![], films().into_iter().map(|m| MovieIn { source_id: format!("x{}", m.source_id), ..m }).collect());
    assert_eq!(plays(&db), "fr SD");
    load(&db, &a, vec![], films().into_iter().take(2).collect());
    assert_eq!(plays(&db), "fr HD");
    // Finished: the next time is a new one.
    progress(100_000);
    assert_eq!(plays(&db), "en FHD");
}

/// Regression: a refresh replaced the search entry of every title it listed
/// again, changed or not, which took most of its time.
#[test]
fn a_title_listed_again_keeps_its_search_entry() {
    let db = Database::open_in_memory().unwrap();
    let a = source(&db, "A");
    load(&db, &a, vec![], vec![mv("1", "Heat (1995)", 1)]);
    // Rows changed by a statement, those its triggers change included.
    let changed = |sql: &str| {
        db.with_conn(|c| {
            let count = |c: &rusqlite::Connection| c.query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0));
            let before = count(c)?;
            c.execute(sql, [])?;
            Ok(count(c)? - before)
        })
        .unwrap()
    };
    assert_eq!(changed("UPDATE movies SET title = title"), 1);
    assert!(changed("UPDATE movies SET title = 'Ronin'") > 1);
    let found = |text: &str| db.with_conn(|c| library::search(c, text, 20)).unwrap().len();
    assert_eq!((found("ronin"), found("heat")), (1, 0));
}

#[test]
fn favorite_films_page_by_title_and_only_from_this_playlist() {
    let db = Database::open_in_memory().unwrap();
    let a = source(&db, "A");
    let b = source(&db, "B");
    load(&db, &a, vec![], ["Delta", "Alpha", "Echo", "Bravo", "Charlie"].iter().enumerate().map(|(i, t)| mv(&i.to_string(), t, 1)).collect());
    load(&db, &b, vec![], vec![mv("z", "Aardvark", 1)]);
    // All but "Bravo", and one only the other playlist has.
    db.with_conn(|c| Ok(c.execute("INSERT INTO favorites (movie_id) SELECT id FROM movies WHERE title <> 'Bravo' ORDER BY id DESC", [])?)).unwrap();
    let mut query = LibraryQuery { favorites_only: true, sort: Some(SortOrder::Title), limit: Some(3), ..q() };
    let mut pages = Vec::new();
    loop {
        let page = db.with_conn(|c| library::movies(c, &query)).unwrap();
        pages.push(page.items.into_iter().map(|m| m.title).collect::<Vec<_>>());
        query.cursor = page.next_cursor;
        if query.cursor.is_none() {
            break;
        }
    }
    assert_eq!(pages, [vec!["Alpha", "Charlie", "Delta"], vec!["Echo"]]);
}

#[test]
fn search_is_limited_to_enabled_sources() {
    let db = Database::open_in_memory().unwrap();
    let a = source(&db, "A");
    let b = source(&db, "B");
    load(&db, &a, vec![ch("1", "Arte", "x")], vec![]);
    load(&db, &b, vec![ch("2", "Arte Kids", "x")], vec![]);
    let found = |db: &Database| db.with_conn(|c| library::search(c, "arte", 20)).unwrap().into_iter().map(|h| h.title).collect::<Vec<_>>();
    assert_eq!(found(&db), ["Arte"], "the active playlist only");
    let b_id = provider(&db, "B");
    db.with_conn(|c| connections::set_default(c, &b_id)).unwrap();
    assert_eq!(found(&db), ["Arte Kids"]);
    let b_id = provider(&db, "B");
    db.with_conn(|c| connections::set_enabled(c, &b_id, false)).unwrap();
    assert_eq!(found(&db), ["Arte"], "a disabled playlist is never searched");
}

#[test]
fn display_titles_drop_tags_and_versions_keep_their_language() {
    // The tagged source happens to be imported first; A is the active playlist.
    let db = Database::open_in_memory().unwrap();
    let a = source(&db, "A");
    let b = source(&db, "B");
    load(&db, &b, vec![], vec![mv("fr", "FR: Heat (1995)", 1)]);
    load(&db, &a, vec![], vec![mv("multi", "Heat (1995) MULTI", 1), mv("plain", "Heat (1995)", 1)]);
    let page = db.with_conn(|c| library::movies(c, &q())).unwrap();
    assert_eq!(page.items.len(), 1);
    let heat = &page.items[0];
    assert_eq!((heat.title.as_str(), heat.year, heat.variants), ("Heat", Some(1995), 2));
    assert_eq!(heat.languages, ["multi"]);
    // The version list still offers every enabled playlist's copy.
    let all = db.with_conn(|c| library::variants(c, ItemRef { kind: ItemKind::Movie, id: heat.movie_id.0 })).unwrap();
    assert_eq!(all.len(), 3);

    // A title stored with its tag by an older build is cleaned on the next import.
    db.with_conn(|c| Ok(c.execute("UPDATE movies SET title = 'FR: Heat'", [])?)).unwrap();
    load(&db, &a, vec![], vec![mv("multi", "Heat (1995) MULTI", 1)]);
    assert_eq!(db.with_conn(|c| library::movies(c, &q())).unwrap().items[0].title, "Heat");
}

#[test]
fn imports_index_titles_for_search_once_at_the_end() {
    use super::write;
    let db = Database::open_in_memory().unwrap();
    let (a, b) = (source(&db, "A"), source(&db, "B"));
    let indexed = |db: &Database| db.with_conn(|c| Ok(c.query_row("SELECT count(*) FROM search_index WHERE kind = 'channel'", [], |r| r.get::<_, i64>(0))?)).unwrap();
    let batch = |id: &str, name: &str| CatalogBatch { channels: vec![ch(id, name, "x")], ..CatalogBatch::default() };

    // Two imports overlap: nothing is indexed row by row, and the index is built when the last one ends.
    let mut sa = db.with_conn(|c| write::begin(c, &a)).unwrap();
    let mut sb = db.with_conn(|c| write::begin(c, &b)).unwrap();
    db.with_conn(|c| sa.write(c, &batch("1", "Arte"), None)).unwrap();
    db.with_conn(|c| sb.write(c, &batch("2", "Arte Kids"), None)).unwrap();
    assert_eq!(indexed(&db), 0);
    db.with_conn(|c| sa.publish(c, "direct")).unwrap();
    assert_eq!(indexed(&db), 0, "B is still writing");
    db.with_conn(|c| sb.publish(c, "direct")).unwrap();
    assert_eq!(indexed(&db), 2);
    assert_eq!(db.with_conn(|c| library::search(c, "arte", 20)).unwrap().len(), 1, "the active playlist's channel");

    // Rows written by an import that never finished are indexed at the next start.
    let mut sc = db.with_conn(|c| write::begin(c, &a)).unwrap();
    db.with_conn(|c| sc.write(c, &batch("3", "Euronews"), None)).unwrap();
    drop(sc);
    db.with_conn(write::recover).unwrap();
    assert_eq!(indexed(&db), 3);
    let paused: i64 = db.with_conn(|c| Ok(c.query_row("SELECT count(*) FROM search_deferred", [], |r| r.get(0))?)).unwrap();
    assert_eq!(paused, 0, "per-row indexing resumes");
}
