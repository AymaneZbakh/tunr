//! Tests for migrations, user data, metadata, downloads/recordings and EPG.

use rusqlite::Connection;
use serde_json::json;

use crate::catalog::epg::{self, ProgramIn};
use crate::catalog::write::replace_playlist;
use crate::catalog::{CatalogBatch, ChannelIn, ClassSource, MovieIn};
use crate::connections::{self, MemoryVault, ProviderInput, ProviderKind};
use crate::db::{self, Database, Migration, MIGRATIONS};
use crate::error::AppError;
use crate::ids::{ChannelId, MovieId, PlaylistId};
use crate::metadata::{self, MetaField, MetaTarget};
use crate::userdata::{self, FavoriteTarget, PlayTarget, ProgressTarget};

fn seeded() -> (Database, PlaylistId, MovieId, ChannelId) {
    let db = Database::open_in_memory().unwrap();
    let vault = MemoryVault::default();
    let input = ProviderInput { kind: ProviderKind::M3u, name: "A".into(), config: json!({}), secret: None };
    let p = db.with_conn(|c| connections::create(c, &vault, &input)).unwrap().playlists[0].id.clone();
    let batch = CatalogBatch {
        channels: vec![ChannelIn {
            source_id: "c1".into(),
            name: "News One".into(),
            number: Some(1),
            category: None,
            logo: None,
            epg_id: Some("news.one".into()),
            catchup_days: 0,
            locator: json!({"type": "url", "url": "http://h/c1"}),
            raw: json!({}),
            class_source: ClassSource::Default,
        }],
        movies: vec![MovieIn {
            source_id: "m1".into(),
            title: "Heat".into(),
            year: Some(1995),
            category: None,
            poster: None,
            overview: None,
            rating: None,
            runtime_min: None,
            added_at: None,
            container: None,
            locator: json!({"type": "url", "url": "http://h/m1"}),
            raw: json!({}),
            class_source: ClassSource::Default,
        }],
        ..CatalogBatch::default()
    };
    db.with_conn(|c| replace_playlist(c, &p, &batch, None)).unwrap();
    let (m, ch) = db
        .with_conn(|c| {
            Ok((
                c.query_row("SELECT id FROM movies", [], |r| r.get(0))?,
                c.query_row("SELECT id FROM channels", [], |r| r.get(0))?,
            ))
        })
        .unwrap();
    (db, p, m, ch)
}

/* -------------------------------------------------------------- migrations */

#[test]
fn upgrade_from_v1_backs_up_and_keeps_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tunr.db");
    {
        // A database created by the Stage 00 build (schema v1) with a saved setting.
        let mut c = Connection::open(&path).unwrap();
        db::migrate(&mut c, &MIGRATIONS[..1]).unwrap();
        c.execute("INSERT INTO settings (key, value) VALUES ('app', '{\"defaultVolume\": 33}')", []).unwrap();
    }
    let db = Database::open(&path).unwrap();
    db.with_conn(|c| {
        assert_eq!(db::schema_version(c)?, MIGRATIONS.last().unwrap().version);
        let v: String = c.query_row("SELECT value FROM settings WHERE key = 'app'", [], |r| r.get(0))?;
        assert!(v.contains("33"), "existing settings survive the upgrade");
        assert!(db::integrity_check(c)?.ok);
        Ok(())
    })
    .unwrap();
    let backup = path.with_extension(format!("pre-v{}.bak", MIGRATIONS.last().unwrap().version));
    assert!(backup.exists(), "a pre-migration backup is written");
    let b = Connection::open(&backup).unwrap();
    assert_eq!(db::schema_version(&b).unwrap(), 1, "backup is the untouched v1 database");
}

#[test]
fn migration_leaving_dangling_references_is_rolled_back() {
    const BAD: &[Migration] = &[
        Migration { version: 1, name: "parent", sql: "CREATE TABLE p (id INTEGER PRIMARY KEY);" },
        Migration {
            version: 2,
            name: "orphans",
            sql: "CREATE TABLE c (id INTEGER PRIMARY KEY, p_id INTEGER REFERENCES p(id));
                  PRAGMA defer_foreign_keys = ON;
                  INSERT INTO c (p_id) VALUES (42);",
        },
    ];
    let mut conn = Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    let err = db::migrate(&mut conn, BAD).unwrap_err();
    assert!(matches!(err, AppError::Migration(_)), "{err:?}");
    assert_eq!(db::schema_version(&conn).unwrap(), 1);
    let exists: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE name = 'c'", [], |r| r.get(0)).unwrap();
    assert_eq!(exists, 0);
}

#[test]
fn fresh_database_passes_integrity_check() {
    let db = Database::open_in_memory().unwrap();
    let report = db.with_conn(|c| db::integrity_check(c)).unwrap();
    assert!(report.ok, "{report:?}");
    assert_eq!(report.schema_version, MIGRATIONS.last().unwrap().version);
}

#[test]
fn integrity_check_detects_and_rebuild_repairs_search_orphans() {
    let (db, _, _, _) = seeded();
    db.with_conn(|c| {
        c.execute("INSERT INTO search_index (title, kind, item_id) VALUES ('ghost', 'movie', 9999)", [])?;
        assert_eq!(db::integrity_check(c)?.search_index_orphans, 1);
        db::rebuild_search_index(c)?;
        assert!(db::integrity_check(c)?.ok);
        Ok(())
    })
    .unwrap();
}

/* -------------------------------------------------------------- user data */

#[test]
fn favorites_toggle_and_reject_missing_items() {
    let (db, _, movie, channel) = seeded();
    assert!(db.with_conn(|c| userdata::toggle_favorite(c, FavoriteTarget::Movie(movie))).unwrap());
    assert!(db.with_conn(|c| userdata::toggle_favorite(c, FavoriteTarget::Channel(channel))).unwrap());
    assert_eq!(db.with_conn(|c| userdata::favorites(c)).unwrap().len(), 2);
    assert!(!db.with_conn(|c| userdata::toggle_favorite(c, FavoriteTarget::Movie(movie))).unwrap());
    assert!(matches!(
        db.with_conn(|c| userdata::toggle_favorite(c, FavoriteTarget::Movie(MovieId(424242)))),
        Err(AppError::InvalidInput(_))
    ));
    // Wire format is tagged and typed.
    assert_eq!(serde_json::to_value(FavoriteTarget::Channel(channel)).unwrap(), json!({"kind": "channel", "id": channel.0}));
}

#[test]
fn progress_completes_near_the_end_and_feeds_continue_watching() {
    let (db, _, movie, _) = seeded();
    let p = db.with_conn(|c| userdata::set_progress(c, ProgressTarget::Movie(movie), 600_000, Some(6_000_000))).unwrap();
    assert!(!p.completed);
    assert_eq!(db.with_conn(|c| userdata::continue_watching(c, 10)).unwrap().len(), 1);
    let p = db.with_conn(|c| userdata::set_progress(c, ProgressTarget::Movie(movie), 5_800_000, None)).unwrap();
    assert!(p.completed, "96% with the remembered duration counts as watched");
    assert_eq!(p.duration_ms, Some(6_000_000));
    assert!(db.with_conn(|c| userdata::continue_watching(c, 10)).unwrap().is_empty());
    assert!(db.with_conn(|c| userdata::set_progress(c, ProgressTarget::Movie(movie), -1, None)).is_err());
}

#[test]
fn history_pages_newest_first() {
    let (db, _, movie, channel) = seeded();
    db.with_conn(|c| {
        for t in 0..25 {
            let target = if t % 2 == 0 { PlayTarget::Movie(movie) } else { PlayTarget::Channel(channel) };
            let id = userdata::record_start(c, target, 1_000 + t)?;
            userdata::record_end(c, id, 1_000 + t + 5, Some(5_000))?;
        }
        let first = userdata::history(c, None, 10)?;
        assert_eq!(first.items.len(), 10);
        assert_eq!(first.items[0].started_at, 1_024);
        let second = userdata::history(c, first.next_cursor.as_deref(), 10)?;
        assert_eq!(second.items[0].started_at, 1_014);
        let third = userdata::history(c, second.next_cursor.as_deref(), 10)?;
        assert_eq!(third.items.len(), 5);
        assert!(third.next_cursor.is_none());
        assert_eq!(userdata::clear_history(c)?, 25);
        Ok(())
    })
    .unwrap();
}

/* --------------------------------------------------------------- metadata */

#[test]
fn overrides_win_and_validate() {
    let (db, p, movie, _) = seeded();
    db.with_conn(|c| {
        metadata::set_match(c, MetaTarget::Movie(movie), "tmdb", "949", 0.97, &json!({"title": "Heat"}))?;
        metadata::set_match(c, MetaTarget::Movie(movie), "tmdb", "949", 0.99, &json!({"title": "Heat"}))?;
        assert_eq!(metadata::matches(c, MetaTarget::Movie(movie))?.len(), 1, "one match per service, updated in place");
        assert!(metadata::set_match(c, MetaTarget::Movie(movie), "tmdb", "1", 1.5, &json!({})).is_err());

        metadata::set_override(c, MetaTarget::Movie(movie), MetaField::Title, Some(&json!("Heat (Director's Cut)")))?;
        assert!(metadata::set_override(c, MetaTarget::Movie(movie), MetaField::Year, Some(&json!("soon"))).is_err());
        assert!(metadata::set_override(c, MetaTarget::Movie(movie), MetaField::Rating, Some(&json!(11))).is_err());
        Ok(())
    })
    .unwrap();
    let page = db
        .with_conn(|c| crate::catalog::query::movies(c, &crate::catalog::PageQuery::new(p)))
        .unwrap();
    assert_eq!(page.items[0].title, "Heat (Director's Cut)", "listings show the override");
    db.with_conn(|c| metadata::set_override(c, MetaTarget::Movie(movie), MetaField::Title, None)).unwrap();
    assert!(db.with_conn(|c| metadata::override_value(c, MetaTarget::Movie(movie), MetaField::Title)).unwrap().is_none());
}

/* ------------------------------------------------------------------- epg */

#[test]
fn epg_stores_windows_and_prunes() {
    let (db, p, _, _) = seeded();
    let progs: Vec<ProgramIn> = (0..48)
        .map(|h| ProgramIn {
            epg_channel: "news.one".into(),
            start_ms: h * 3_600_000,
            end_ms: (h + 1) * 3_600_000,
            title: format!("Bulletin {h}"),
            description: None,
            category: None,
            episode_num: None,
            icon: None,
        })
        .chain(std::iter::once(ProgramIn {
            epg_channel: "news.one".into(),
            start_ms: 10,
            end_ms: 5, // invalid: skipped, not an error
            title: "Bad".into(),
            description: None,
            category: None,
            episode_num: None,
            icon: None,
        }))
        .collect();
    assert_eq!(db.with_conn(|c| epg::store_programs(c, Some(&p), &progs, None)).unwrap(), 48);
    // Re-storing updates in place rather than duplicating.
    assert_eq!(db.with_conn(|c| epg::store_programs(c, Some(&p), &progs[..2], None)).unwrap(), 2);
    let window = db.with_conn(|c| epg::programs_between(c, "news.one", 3_600_000 + 1, 3 * 3_600_000)).unwrap();
    assert_eq!(window.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Bulletin 1", "Bulletin 2"]);
    assert_eq!(db.with_conn(|c| epg::prune_before(c, 24 * 3_600_000)).unwrap(), 23);
}

#[test]
fn upgrade_from_v2_keeps_catalog_rows_visible() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tunr.db");
    {
        // A Stage 02 database (schema v2) with one imported channel.
        let mut c = Connection::open(&path).unwrap();
        c.pragma_update(None, "foreign_keys", true).unwrap();
        db::migrate(&mut c, &MIGRATIONS[..2]).unwrap();
        c.execute_batch(
            "INSERT INTO providers (id, kind, name) VALUES ('11111111-1111-4111-8111-111111111111', 'm3u', 'Old');
             INSERT INTO playlists (id, provider_id, name) VALUES ('22222222-2222-4222-8222-222222222222', '11111111-1111-4111-8111-111111111111', 'Old');
             INSERT INTO channels (identity_key, name) VALUES ('channel:news', 'News');
             INSERT INTO channel_variants (channel_id, playlist_id, source_id, name, locator, position)
                VALUES (1, '22222222-2222-4222-8222-222222222222', 's1', 'News', '{\"type\":\"url\",\"url\":\"http://h/1\"}', 0);",
        )
        .unwrap();
    }
    let db = Database::open(&path).unwrap();
    let p = PlaylistId::parse("22222222-2222-4222-8222-222222222222").unwrap();
    let page = db.with_conn(|c| crate::catalog::query::channels(c, &crate::catalog::PageQuery::new(p))).unwrap();
    assert_eq!(page.items.len(), 1, "rows migrate into generation 0, which is the active generation");
    assert!(db.with_conn(|c| db::integrity_check(c)).unwrap().ok);
}
