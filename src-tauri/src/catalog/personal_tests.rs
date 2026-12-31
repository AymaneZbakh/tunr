//! Stage 09: Home, grouped search, recent searches, favourite folders, watch
//! history and saved interface state, against a real (in-memory) database.

use serde_json::json;

use super::epg::{store_programs, ProgramIn};
use super::home;
use super::search::{self, SearchGroup, SearchRequest};
use super::write::replace_playlist;
use super::*;
use crate::connections::{self, MemoryVault, ProviderInput, ProviderKind};
use crate::db::Database;
use crate::ids::{ChannelId, EpisodeId, MovieId, PlaylistId, SeriesId};
use crate::settings::{self, UiState};
use crate::userdata::{self, FavoriteTarget, HistoryKind, PlayTarget, ProgressTarget};

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;

fn source(db: &Database, name: &str) -> PlaylistId {
    let vault = MemoryVault::default();
    let input = ProviderInput { kind: ProviderKind::M3u, name: name.into(), config: json!({"path": "C:/x.m3u"}), secret: None };
    db.with_conn(|c| connections::create(c, &vault, &input)).unwrap().playlists[0].id.clone()
}

fn ch(id: &str, name: &str, epg: Option<&str>) -> ChannelIn {
    ChannelIn {
        source_id: id.into(),
        name: name.into(),
        number: None,
        category: Some("General".into()),
        logo: None,
        epg_id: epg.map(Into::into),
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

fn series(id: &str, title: &str) -> SeriesIn {
    SeriesIn {
        source_id: id.into(),
        title: title.into(),
        year: None,
        category: Some("Shows".into()),
        poster: None,
        overview: None,
        rating: None,
        added_at: Some(10),
        raw: json!({}),
        class_source: ClassSource::Default,
    }
}

fn ep(series: &str, id: &str, season: i32, number: i32, title: &str) -> EpisodeIn {
    EpisodeIn {
        series_source_id: series.into(),
        source_id: id.into(),
        season,
        number,
        title: title.into(),
        locator: json!({"type": "url", "url": format!("http://h/{id}.mkv")}),
        raw: json!({}),
        ..EpisodeIn::default()
    }
}

fn program(key: &str, start: i64, hours: i64, title: &str) -> ProgramIn {
    ProgramIn {
        epg_channel: key.into(),
        start_ms: start,
        end_ms: start + hours * HOUR,
        title: title.into(),
        description: None,
        category: None,
        episode_num: None,
        icon: None,
    }
}

fn id_of(db: &Database, sql: &str) -> i64 {
    db.with_conn(|c| Ok(c.query_row(sql, [], |r| r.get(0))?)).unwrap()
}

/// One source with channels, movies, a series with episodes and a guide.
fn library(db: &Database) -> PlaylistId {
    let p = source(db, "Home");
    let batch = CatalogBatch {
        channels: vec![ch("1", "Arte", Some("Arte.fr")), ch("2", "Canal Café", None), ch("3", "Sport One", Some("sport1"))],
        movies: vec![mv("m1", "Café Society", 100), mv("m2", "Heat", 300), mv("m3", "Été 85", 200)],
        series: vec![series("s1", "The Wire")],
        episodes: vec![ep("s1", "e1", 1, 1, "The Target"), ep("s1", "e2", 1, 2, "The Detail"), ep("s1", "e3", 2, 1, "Ebb Tide")],
        ..CatalogBatch::default()
    };
    db.with_conn(|c| replace_playlist(c, &p, &batch, None)).unwrap();
    let programs = [
        program("ARTE.FR", NOW - HOUR, 2, "Le Cinéma de minuit"), // on now; key differs in case
        program("arte.fr", NOW + 3 * HOUR, 1, "Cinema Paradiso"),
        program("arte.fr", NOW - 5 * HOUR, 1, "Cinéma ended earlier"), // over: not offered
        program("arte.fr", NOW + 10 * 24 * HOUR, 1, "Cinema far ahead"), // beyond a week
        program("unknown.id", NOW, 1, "Cinema nowhere"),                  // no channel
    ];
    db.with_conn(|c| store_programs(c, Some(&p), &programs, None).map(|_| ())).unwrap();
    p
}

fn find(db: &Database, text: &str) -> search::SearchResults {
    let req = SearchRequest { text: text.into(), ..SearchRequest::default() };
    db.with_conn(|c| search::search(c, &req, NOW)).unwrap()
}

#[test]
fn search_groups_every_kind_and_folds_accents() {
    let db = Database::open_in_memory().unwrap();
    library(&db);

    let r = find(&db, "cafe");
    assert_eq!(r.channels.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Canal Café"]);
    assert_eq!(r.movies.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["Café Society"]);
    // And the other way round: an accent in the query matches a title without one.
    assert_eq!(find(&db, "été").movies.len(), 1);
    assert_eq!(find(&db, "ete").movies.len(), 1);

    let r = find(&db, "detail");
    assert_eq!(r.episodes.len(), 1);
    let e = &r.episodes[0];
    assert_eq!((e.series_title.as_str(), e.season, e.number, e.title.as_str()), ("The Wire", 1, 2, "The Detail"));

    let r = find(&db, "cinema");
    let titles: Vec<&str> = r.programs.iter().map(|p| p.title.as_str()).collect();
    assert_eq!(titles, ["Le Cinéma de minuit", "Cinema Paradiso"], "on now first, then upcoming; ended, far-off and unmapped left out");
    assert!(r.programs.iter().all(|p| p.channel_name == "Arte"));

    // Groups can be limited, and an empty query returns nothing.
    let req = SearchRequest { text: "cafe".into(), groups: vec![SearchGroup::Movies], ..SearchRequest::default() };
    let only = db.with_conn(|c| search::search(c, &req, NOW)).unwrap();
    assert!(only.channels.is_empty() && only.movies.len() == 1);
    assert_eq!(find(&db, "  ").movies.len(), 0);
}

#[test]
fn search_follows_the_users_guide_mapping() {
    let db = Database::open_in_memory().unwrap();
    library(&db);
    let sport = id_of(&db, "SELECT id FROM channels WHERE name = 'Sport One'");
    // The user maps Sport One to Arte's guide: Arte's programmes now show on it…
    db.with_conn(|c| Ok(c.execute("INSERT INTO epg_mappings (channel_id, epg_channel) VALUES (?1, 'arte.fr')", [sport])?)).unwrap();
    let r = find(&db, "paradiso");
    assert_eq!(r.programs.iter().map(|p| p.channel_name.as_str()).collect::<Vec<_>>(), ["Sport One"]);
}

#[test]
fn search_is_limited_to_enabled_or_chosen_sources() {
    let db = Database::open_in_memory().unwrap();
    let a = library(&db);
    let b = source(&db, "Other");
    let batch = CatalogBatch { movies: vec![mv("x", "Heat Wave", 1)], ..CatalogBatch::default() };
    db.with_conn(|c| replace_playlist(c, &b, &batch, None)).unwrap();
    assert_eq!(find(&db, "heat").movies.len(), 1, "the active playlist only");
    let in_b = SearchRequest { text: "heat".into(), playlist_id: Some(b.clone()), ..SearchRequest::default() };
    assert_eq!(db.with_conn(|c| search::search(c, &in_b, NOW)).unwrap().movies[0].title, "Heat Wave", "or the one asked for");

    let req = SearchRequest { text: "heat".into(), playlist_id: Some(a.clone()), ..SearchRequest::default() };
    let r = db.with_conn(|c| search::search(c, &req, NOW)).unwrap();
    assert_eq!(r.movies.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["Heat"]);

    let provider_b = db.with_conn(|c| connections::list(c)).unwrap().into_iter().find(|p| p.name == "Other").unwrap().id;
    db.with_conn(|c| connections::set_enabled(c, &provider_b, false)).unwrap();
    assert!(db.with_conn(|c| search::search(c, &in_b, NOW)).unwrap().movies.is_empty(), "a disabled source's titles are not offered");
}

#[test]
fn recent_searches_are_deduplicated_capped_and_forgettable() {
    let db = Database::open_in_memory().unwrap();
    db.with_conn(|c| {
        search::remember(c, "  The   Wire ", 1)?;
        search::remember(c, "heat", 2)?;
        search::remember(c, "the wire", 3)?; // same search, different case
        search::remember(c, "", 4)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(db.with_conn(|c| search::recent(c)).unwrap(), ["the wire", "heat"]);
    db.with_conn(|c| {
        for i in 0..30 {
            search::remember(c, &format!("q{i}"), 10 + i)?;
        }
        Ok(())
    })
    .unwrap();
    let recent = db.with_conn(|c| search::recent(c)).unwrap();
    assert_eq!(recent.len(), search::RECENT_LIMIT as usize);
    assert_eq!(recent[0], "q29");
    db.with_conn(|c| search::forget(c, Some("q29"))).unwrap();
    assert_eq!(db.with_conn(|c| search::recent(c)).unwrap()[0], "q28");
    db.with_conn(|c| search::forget(c, None)).unwrap();
    assert!(db.with_conn(|c| search::recent(c)).unwrap().is_empty());
}

#[test]
fn home_shows_only_real_rows() {
    let db = Database::open_in_memory().unwrap();
    // Nothing imported, nothing watched: every row is empty.
    let empty = db.with_conn(|c| home::home(c)).unwrap();
    assert!(empty.featured.is_empty() && empty.top.is_none() && empty.continue_movies.is_empty() && empty.recent_movies.is_empty() && empty.recommended.is_none());

    library(&db);
    let heat = MovieId(id_of(&db, "SELECT id FROM movies WHERE title = 'Heat'"));
    let detail = EpisodeId(id_of(&db, "SELECT id FROM episodes WHERE title = 'The Detail'"));
    db.with_conn(|c| {
        userdata::set_progress(c, ProgressTarget::Movie(heat), 20 * 60_000, Some(100 * 60_000))?;
        c.execute("UPDATE watch_progress SET updated_at = 1", [])?;
        userdata::set_progress(c, ProgressTarget::Episode(detail), 10 * 60_000, Some(50 * 60_000))?;
        Ok(())
    })
    .unwrap();
    let h = db.with_conn(|c| home::home(c)).unwrap();
    let hero = h.featured.first().cloned().expect("a resume point leads the banner");
    assert_eq!((hero.title.as_str(), hero.subtitle.as_deref()), ("The Wire", Some("S1 · E2 · The Detail")), "the latest resume point");
    assert_eq!(h.featured.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["The Wire", "Heat"], "resume points lead; titles without artwork are not featured");
    assert!(h.featured.iter().all(|f| f.source.is_some()), "a featured title names the source that offers it");
    assert_eq!(h.continue_movies.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["Heat"]);
    assert_eq!(h.continue_series.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["The Wire"]);
    assert_eq!(h.recent_movies.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["Heat", "Été 85", "Café Society"], "newest first");
    // No genres in this library: no recommendation is made up.
    assert!(h.recommended.is_none());
}

#[test]
fn folders_group_favourites_without_owning_them() {
    let db = Database::open_in_memory().unwrap();
    library(&db);
    let heat = FavoriteTarget::Movie(MovieId(id_of(&db, "SELECT id FROM movies WHERE title = 'Heat'")));
    let arte = FavoriteTarget::Channel(ChannelId(id_of(&db, "SELECT id FROM channels WHERE name = 'Arte'")));
    let wire = FavoriteTarget::Series(SeriesId(id_of(&db, "SELECT id FROM series WHERE title = 'The Wire'")));

    let night = db.with_conn(|c| userdata::create_folder(c, "  Friday   night ")).unwrap();
    assert_eq!(night.name, "Friday night");
    assert!(db.with_conn(|c| userdata::create_folder(c, "friday NIGHT")).is_err(), "names are unique, ignoring case");
    assert!(db.with_conn(|c| userdata::create_folder(c, "   ")).is_err());
    let kids = db.with_conn(|c| userdata::create_folder(c, "Kids")).unwrap();

    // Adding to a folder makes the item a favourite.
    db.with_conn(|c| userdata::set_in_folder(c, night.id, heat, true)).unwrap();
    db.with_conn(|c| userdata::set_in_folder(c, night.id, arte, true)).unwrap();
    db.with_conn(|c| userdata::set_in_folder(c, night.id, heat, true)).unwrap(); // twice: no duplicate
    db.with_conn(|c| userdata::set_in_folder(c, kids.id, heat, true)).unwrap();
    assert_eq!(db.with_conn(|c| userdata::favorites(c)).unwrap().len(), 2);
    assert_eq!(db.with_conn(|c| userdata::folder_items(c, night.id)).unwrap(), [heat, arte], "in the order added");
    let mut of = db.with_conn(|c| userdata::folders_of(c, heat)).unwrap();
    of.sort_unstable();
    assert_eq!(of, [night.id, kids.id]);
    // Taking an item that is not a favourite out of a folder changes nothing.
    db.with_conn(|c| userdata::set_in_folder(c, kids.id, wire, false)).unwrap();
    assert!(!db.with_conn(|c| userdata::favorites(c)).unwrap().contains(&wire));

    db.with_conn(|c| userdata::reorder_folders(c, &[kids.id, night.id])).unwrap();
    let names: Vec<String> = db.with_conn(|c| userdata::folders(c)).unwrap().into_iter().map(|f| f.name).collect();
    assert_eq!(names, ["Kids", "Friday night"]);
    db.with_conn(|c| userdata::rename_folder(c, kids.id, "Family")).unwrap();

    // Unfavouriting removes the item from every folder.
    db.with_conn(|c| userdata::toggle_favorite(c, heat)).unwrap();
    assert_eq!(db.with_conn(|c| userdata::folder_items(c, night.id)).unwrap(), [arte]);
    // Deleting a folder keeps its favourites.
    db.with_conn(|c| userdata::delete_folder(c, night.id)).unwrap();
    assert_eq!(db.with_conn(|c| userdata::favorites(c)).unwrap(), [arte]);
    let left = db.with_conn(|c| userdata::folders(c)).unwrap();
    assert_eq!((left.len(), left[0].name.as_str(), left[0].count), (1, "Family", 0));
}

#[test]
fn history_lists_each_item_once_and_can_be_cleared() {
    let db = Database::open_in_memory().unwrap();
    library(&db);
    let arte = ChannelId(id_of(&db, "SELECT id FROM channels WHERE name = 'Arte'"));
    let heat = MovieId(id_of(&db, "SELECT id FROM movies WHERE title = 'Heat'"));
    let detail = EpisodeId(id_of(&db, "SELECT id FROM episodes WHERE title = 'The Detail'"));
    db.with_conn(|c| {
        userdata::record_start(c, PlayTarget::Channel(arte), 10)?;
        userdata::record_start(c, PlayTarget::Movie(heat), 20)?;
        userdata::record_start(c, PlayTarget::Channel(arte), 30)?;
        userdata::record_start(c, PlayTarget::Episode(detail), 40)?;
        userdata::set_progress(c, ProgressTarget::Movie(heat), 30 * 60_000, Some(100 * 60_000))?;
        Ok(())
    })
    .unwrap();

    let page = db.with_conn(|c| userdata::watched(c, None, 0, 50)).unwrap();
    let rows: Vec<(&str, u32)> = page.items.iter().map(|w| (w.title.as_str(), w.plays)).collect();
    assert_eq!(rows, [("The Wire", 1), ("Arte", 2), ("Heat", 1)], "latest play first, each item once");
    assert_eq!(page.items[0].subtitle.as_deref(), Some("S1 · E2 · The Detail"));
    assert_eq!(page.items[2].position_ms, Some(30 * 60_000));
    assert!(page.next.is_none());

    let paged = db.with_conn(|c| userdata::watched(c, None, 0, 2)).unwrap();
    assert_eq!((paged.items.len(), paged.next), (2, Some(2)));
    let channels = db.with_conn(|c| userdata::watched(c, Some(HistoryKind::Channel), 0, 50)).unwrap();
    assert_eq!(channels.items.len(), 1);

    // Watched / unwatched.
    db.with_conn(|c| userdata::mark_watched(c, ProgressTarget::Movie(heat), true)).unwrap();
    let p = db.with_conn(|c| userdata::progress(c, ProgressTarget::Movie(heat))).unwrap().unwrap();
    assert!(p.completed && p.position_ms == 100 * 60_000);
    assert!(db.with_conn(|c| userdata::continue_watching(c, 10)).unwrap().is_empty(), "a watched film leaves Continue Watching");
    db.with_conn(|c| userdata::mark_watched(c, ProgressTarget::Movie(heat), false)).unwrap();
    assert!(db.with_conn(|c| userdata::progress(c, ProgressTarget::Movie(heat))).unwrap().is_none());
    // Marking something never started as watched works too.
    db.with_conn(|c| userdata::mark_watched(c, ProgressTarget::Episode(detail), true)).unwrap();
    assert!(db.with_conn(|c| userdata::progress(c, ProgressTarget::Episode(detail))).unwrap().unwrap().completed);

    // Forget one item, clear one kind, clear everything.
    assert_eq!(db.with_conn(|c| userdata::forget_played(c, PlayTarget::Channel(arte))).unwrap(), 2);
    assert_eq!(db.with_conn(|c| userdata::clear_history_of(c, Some(HistoryKind::Movie))).unwrap(), 1);
    assert_eq!(db.with_conn(|c| userdata::watched(c, None, 0, 50)).unwrap().items.len(), 1);
    assert_eq!(db.with_conn(|c| userdata::clear_history_of(c, None)).unwrap(), 1);
}

#[test]
fn the_last_screen_is_restored_and_bad_state_is_ignored() {
    let db = Database::open_in_memory().unwrap();
    assert_eq!(db.with_conn(|c| settings::load_ui_state(c)).unwrap(), UiState::default());
    let s = UiState { view: "settings".into(), settings_tab: "privacy".into() };
    db.with_conn(|c| settings::save_ui_state(c, &s)).unwrap();
    assert_eq!(db.with_conn(|c| settings::load_ui_state(c)).unwrap(), s);
    assert!(db.with_conn(|c| settings::save_ui_state(c, &UiState { view: "nowhere".into(), settings_tab: "general".into() })).is_err());
    // A damaged row falls back to Home instead of failing startup.
    db.with_conn(|c| Ok(c.execute("UPDATE settings SET value = '{\"view\":\"gone\"}' WHERE key = 'ui'", [])?)).unwrap();
    assert_eq!(db.with_conn(|c| settings::load_ui_state(c)).unwrap(), UiState::default());
}

#[test]
fn search_indexes_follow_changes_and_rebuild() {
    let db = Database::open_in_memory().unwrap();
    library(&db);
    db.with_conn(|c| Ok(c.execute("UPDATE episodes SET title = 'Old Cases' WHERE title = 'The Detail'", [])?)).unwrap();
    assert!(find(&db, "detail").episodes.is_empty());
    assert_eq!(find(&db, "cases").episodes.len(), 1);
    db.with_conn(|c| Ok(c.execute("DELETE FROM epg_programs WHERE title = 'Cinema Paradiso'", [])?)).unwrap();
    assert_eq!(find(&db, "paradiso").programs.len(), 0);
    db.with_conn(crate::db::rebuild_search_index).unwrap();
    assert_eq!(find(&db, "cases").episodes.len(), 1);
    assert_eq!(find(&db, "minuit").programs.len(), 1);
    let report = db.with_conn(|c| crate::db::integrity_check(c)).unwrap();
    assert!(report.ok, "{report:?}");
}
