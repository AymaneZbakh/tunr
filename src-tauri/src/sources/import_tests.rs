//! End-to-end import tests against a local HTTP server and an on-disk database.

use std::sync::{Arc, Mutex};

use reqwest::Url;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::import::{self, ImportOptions, ImportPhase, ImportProgress, ImportReport, ImportRequest};
use super::{Origin, SourceSpec, XtreamAccount};
use crate::catalog::{query, PageQuery};
use crate::connections::{self, MemoryVault, ProviderInput, ProviderKind};
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::ids::PlaylistId;
use crate::net::{self, RequestProfile};
use crate::testkit::{Reply, TestServer};

struct Fixture {
    _dir: tempfile::TempDir,
    db: Database,
    playlist: PlaylistId,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("t.db")).unwrap();
    let vault = MemoryVault::default();
    let p = db
        .with_conn(|c| {
            connections::create(c, &vault, &ProviderInput { kind: ProviderKind::M3u, name: "Test".into(), config: json!({}), secret: None })
        })
        .unwrap();
    Fixture { _dir: dir, db, playlist: p.playlists[0].id.clone() }
}

fn m3u_spec(url: &str) -> SourceSpec {
    SourceSpec::M3u { origin: Origin::Url(url.into()), profile: RequestProfile::default(), secret_headers: vec![] }
}

type Events = Arc<Mutex<Vec<ImportProgress>>>;

async fn run_with(f: &Fixture, spec: &SourceSpec, cancel: &CancellationToken, opts: ImportOptions) -> (AppResult<ImportReport>, Events) {
    let events: Events = Arc::default();
    let sink = Arc::clone(&events);
    let client = net::build_client().unwrap();
    let r = import::run(ImportRequest {
        db: &f.db,
        client: &client,
        playlist: &f.playlist,
        spec,
        cancel,
        progress: Arc::new(move |p| sink.lock().unwrap().push(p)),
        options: opts,
    })
    .await;
    (r, events)
}

async fn run(f: &Fixture, spec: &SourceSpec) -> (AppResult<ImportReport>, Events) {
    run_with(f, spec, &CancellationToken::new(), ImportOptions { batch_rows: 1000, first_batch_rows: 100, ..ImportOptions::default() }).await
}

fn count(f: &Fixture, sql: &str) -> i64 {
    f.db.with_conn(|c| Ok(c.query_row(sql, [], |r| r.get(0))?)).unwrap()
}

fn visible_channels(f: &Fixture) -> usize {
    let mut n = 0;
    let mut q = PageQuery::new(f.playlist.clone());
    q.limit = Some(1000);
    loop {
        let page = f.db.with_conn(|c| query::channels(c, &q)).unwrap();
        n += page.items.len();
        match page.next_cursor {
            Some(cur) => q.cursor = Some(cur),
            None => return n,
        }
    }
}

/// Panel-style playlist: live, movies and episodes with the account in the path.
fn panel_playlist(base: &str, live: usize, movies: usize, episodes: usize) -> String {
    let mut s = String::from("#EXTM3U url-tvg=\"http://epg.example/xmltv.php\"\n");
    for i in 0..live {
        s += &format!("#EXTINF:-1 tvg-id=\"ch{i}.tv\" tvg-logo=\"http://l/{i}.png\" group-title=\"Group {}\",Channel {i}\n{base}/live/u/secretpw/{i}.ts\n", i % 7);
    }
    for i in 0..movies {
        s += &format!("#EXTINF:-1 group-title=\"VOD\",Movie {i} ({})\n{base}/movie/u/secretpw/{}.mkv\n", 1990 + i % 30, 100_000 + i);
    }
    for i in 0..episodes {
        s += &format!("#EXTINF:-1 group-title=\"Shows\",Show {} S01E{:02}\n{base}/series/u/secretpw/{}.mp4\n", i % 3, i / 3 + 1, 200_000 + i);
    }
    s
}

#[tokio::test(flavor = "multi_thread")]
async fn m3u_first_import_is_progressive_and_never_stores_the_password() {
    let f = fixture();
    let server = TestServer::start(|r| match r.path.as_str() {
        "/player_api.php" => Reply::status(404),
        _ => {
            let mut body = panel_playlist("http://cdn.example", 1200, 300, 30);
            body += "#EXTINF:-1,Dangling\nnot a url\n#EXTINF:-1,Also dangling\n";
            Reply::text(200, &body).chunked()
        }
    })
    .await;
    let (r, events) = run(&f, &m3u_spec(&server.url("/get.php?username=u&password=secretpw&type=m3u_plus"))).await;
    let report = r.unwrap();
    assert_eq!(report.strategy, "m3u");
    assert_eq!((report.summary.channels, report.summary.movies, report.summary.series, report.summary.episodes), (1200, 300, 3, 30));
    assert_eq!(report.summary.malformed, 2);
    assert_eq!(report.malformed_samples.len(), 2);
    assert!(report.first_commit_ms.is_some() && report.first_record_ms.is_some());
    assert_eq!(visible_channels(&f), 1200);

    let phases: Vec<ImportPhase> = events.lock().unwrap().iter().map(|e| e.phase).collect();
    for p in [ImportPhase::Authenticating, ImportPhase::Downloading, ImportPhase::Importing, ImportPhase::Finalizing, ImportPhase::Ready] {
        assert!(phases.contains(&p), "missing {p:?} in {phases:?}");
    }
    assert!(events.lock().unwrap().iter().any(|e| e.progressive));

    for table in ["channel_variants", "movie_variants", "episode_variants"] {
        let leaked = count(&f, &format!("SELECT count(*) FROM {table} WHERE locator LIKE '%secretpw%' OR raw LIKE '%secretpw%'"));
        assert_eq!(leaked, 0, "{table} holds the password");
    }
    let masked = count(&f, "SELECT count(*) FROM channel_variants WHERE locator LIKE '%{tunr:password}%'");
    assert_eq!(masked, 1200);
    let (status, epg): (String, Option<String>) =
        f.db.with_conn(|c| Ok(c.query_row("SELECT sync_status, epg_url FROM playlists WHERE id = ?1", [&f.playlist], |r| Ok((r.get(0)?, r.get(1)?)))?)).unwrap();
    assert_eq!(status, "ok");
    assert_eq!(epg.as_deref(), Some("http://epg.example/xmltv.php"));
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_is_atomic_and_a_failed_refresh_keeps_the_catalog() {
    let f = fixture();
    let server = TestServer::start(|r| {
        let v1 = panel_playlist("http://cdn.example", 2000, 0, 0);
        match r.hit {
            0 => Reply::text(200, &v1),
            // Second download drops the connection half way.
            1 => Reply::text(200, &v1).cut_after(v1.len() / 2),
            // Third: a different, smaller catalog.
            _ => Reply::text(200, &panel_playlist("http://cdn2.example", 500, 0, 0)),
        }
    })
    .await;
    let spec = m3u_spec(&server.url("/list.m3u"));
    run(&f, &spec).await.0.unwrap();
    assert_eq!(visible_channels(&f), 2000);

    let (r, events) = run(&f, &spec).await;
    assert!(r.is_err());
    assert!(!events.lock().unwrap().iter().any(|e| e.progressive), "a refresh is never progressive");
    assert_eq!(visible_channels(&f), 2000, "old catalog still served");
    assert_eq!(count(&f, "SELECT count(*) FROM channel_variants"), 2000, "staging rows removed");
    let status: String = f.db.with_conn(|c| Ok(c.query_row("SELECT sync_status FROM playlists", [], |r| r.get(0))?)).unwrap();
    assert_eq!(status, "error");

    let report = run(&f, &spec).await.0.unwrap();
    assert_eq!(report.summary.channels, 500);
    assert_eq!(visible_channels(&f), 500);
    assert_eq!(count(&f, "SELECT count(*) FROM channel_variants"), 500, "previous generation deleted");
    assert_eq!(count(&f, "SELECT count(*) FROM channel_variants WHERE locator LIKE '%cdn.example%'"), 0);
}

fn active_generation(f: &Fixture) -> i64 {
    count(f, "SELECT active_generation FROM playlists")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_m3u_refresh_writes_nothing() {
    let f = fixture();
    let version = Arc::new(std::sync::atomic::AtomicUsize::new(1));
    let v = Arc::clone(&version);
    let server = TestServer::start(move |_| {
        let n = v.load(std::sync::atomic::Ordering::Relaxed);
        Reply::text(200, &panel_playlist(&format!("http://cdn{n}.example"), 300, 20, 0)).chunked()
    })
    .await;
    let spec = m3u_spec(&server.url("/list.m3u"));
    let first = run(&f, &spec).await.0.unwrap();
    let gen = active_generation(&f);

    let (r, events) = run(&f, &spec).await;
    let again = r.unwrap();
    assert_eq!(active_generation(&f), gen, "no new generation");
    assert_eq!((again.summary.channels, again.summary.movies), (first.summary.channels, first.summary.movies), "the report is the catalog's");
    assert_eq!(events.lock().unwrap().last().unwrap().phase, ImportPhase::Ready);
    assert_eq!(count(&f, "SELECT count(*) FROM channel_variants"), 300, "no staging rows left");
    assert_eq!(count(&f, "SELECT count(*) FROM playlists WHERE import_state = 'idle' AND sync_status = 'ok'"), 1);
    assert_eq!(count(&f, "SELECT count(*) FROM search_deferred"), 0, "search indexing resumed");

    // A changed playlist is imported again.
    version.store(2, std::sync::atomic::Ordering::Relaxed);
    run(&f, &spec).await.0.unwrap();
    assert!(active_generation(&f) > gen);
    assert_eq!(count(&f, "SELECT count(*) FROM channel_variants WHERE locator LIKE '%cdn2.example%'"), 300);
    assert_eq!(count(&f, "SELECT count(*) FROM channel_variants"), 300);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_body_is_still_imported_when_the_settings_changed() {
    let f = fixture();
    let path = f._dir.path().join("list.m3u");
    std::fs::write(&path, panel_playlist("http://cdn.example", 50, 5, 0)).unwrap();
    let spec = SourceSpec::M3u { origin: Origin::File(path), profile: RequestProfile::default(), secret_headers: vec![] };
    run(&f, &spec).await.0.unwrap();
    let gen = active_generation(&f);
    run(&f, &spec).await.0.unwrap();
    assert_eq!(active_generation(&f), gen, "same file, same settings: kept");

    // Movies switched off: the same file must be imported again without them.
    let mut opts = ImportOptions { batch_rows: 1000, first_batch_rows: 100, ..ImportOptions::default() };
    opts.sections.movies = false;
    let report = run_with(&f, &spec, &CancellationToken::new(), opts).await.0.unwrap();
    assert!(active_generation(&f) > gen);
    assert_eq!((report.summary.channels, report.summary.movies), (50, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn web_page_instead_of_playlist_is_reported() {
    let f = fixture();
    let server = TestServer::start(|_| Reply::text(200, "<!DOCTYPE html><html><body>Login</body></html>")).await;
    let (r, events) = run(&f, &m3u_spec(&server.url("/list.m3u"))).await;
    let err = r.unwrap_err().to_string();
    assert!(err.contains("web page"), "{err}");
    assert_eq!(events.lock().unwrap().last().unwrap().phase, ImportPhase::Failed);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_files_import() {
    let f = fixture();
    let path = f._dir.path().join("list.m3u");
    std::fs::write(&path, panel_playlist("http://cdn.example", 50, 5, 0)).unwrap();
    let spec = SourceSpec::M3u { origin: Origin::File(path), profile: RequestProfile::default(), secret_headers: vec![] };
    let report = run(&f, &spec).await.0.unwrap();
    assert_eq!((report.summary.channels, report.summary.movies), (50, 5));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_first_import_keeps_what_was_committed() {
    let f = fixture();
    let server = TestServer::start(|_| Reply::text(200, &panel_playlist("http://cdn.example", 60_000, 0, 0))).await;
    let cancel = CancellationToken::new();
    let events: Events = Arc::default();
    let (sink, c2) = (Arc::clone(&events), cancel.clone());
    let client = net::build_client().unwrap();
    let r = import::run(ImportRequest {
        db: &f.db,
        client: &client,
        playlist: &f.playlist,
        spec: &m3u_spec(&server.url("/list.m3u")),
        cancel: &cancel,
        progress: Arc::new(move |p: ImportProgress| {
            if p.summary.channels > 0 {
                c2.cancel();
            }
            sink.lock().unwrap().push(p);
        }),
        options: ImportOptions { batch_rows: 1000, first_batch_rows: 100, ..ImportOptions::default() },
    })
    .await;
    assert!(matches!(r, Err(AppError::Cancelled)), "{r:?}");
    assert_eq!(events.lock().unwrap().last().unwrap().phase, ImportPhase::Cancelled);
    let n = visible_channels(&f);
    assert!(n > 0 && n < 60_000, "{n}");
    let err: String = f.db.with_conn(|c| Ok(c.query_row("SELECT sync_error FROM playlists", [], |r| r.get(0))?)).unwrap();
    assert!(err.starts_with("Incomplete"), "{err}");
}

/* ------------------------------------------------------------- Xtream */

fn xtream_server(series_ok: bool, lists_ok: bool) -> impl Fn(&crate::testkit::Request) -> Reply + Send + Sync + 'static {
    move |r| {
        if r.path == "/get.php" {
            return Reply::text(200, &panel_playlist("http://x.example", 10, 2, 0));
        }
        if r.path != "/player_api.php" {
            return Reply::status(404);
        }
        if r.query_param("password").as_deref() != Some("pw") {
            return Reply::text(200, r#"{"user_info":{"auth":0}}"#);
        }
        let action = r.query_param("action").unwrap_or_default();
        if !lists_ok && action.starts_with("get_") && !action.contains("categories") {
            return Reply::text(200, "<html>maintenance</html>");
        }
        match action.as_str() {
            "" => Reply::text(200, r#"{"user_info":{"auth":1,"status":"Active","allowed_output_formats":["m3u8","ts"]},"server_info":{"timezone":"UTC"}}"#),
            "get_live_categories" => Reply::text(200, r#"[{"category_id":"1","category_name":"News"},{"category_id":"2","category_name":"Sports"}]"#),
            "get_vod_categories" => Reply::text(200, r#"[{"category_id":"10","category_name":"Action"}]"#),
            "get_series_categories" => Reply::text(200, r#"{"0":{"category_id":"20","category_name":"Drama"}}"#),
            "get_live_streams" => {
                let items: Vec<String> = (0..3000).map(|i| format!(r#"{{"num":{i},"name":"Live {i}","stream_id":{i},"category_id":"{}","epg_channel_id":"l{i}"}}"#, 1 + i % 2)).collect();
                Reply::text(200, &format!("[{}]", items.join(","))).chunked()
            }
            "get_vod_streams" => {
                let items: Vec<String> = (0..800).map(|i| format!(r#"{{"name":"Film {i} (2001)","stream_id":"{}","category_id":"10","container_extension":"mkv","rating":"7.1"}}"#, 5000 + i)).collect();
                Reply::text(200, &format!("[{}]", items.join(",")))
            }
            "get_series" if series_ok => Reply::text(200, r#"[{"series_id":"77","name":"Drama Show","category_id":"20","plot":"Plot"},{"series_id":"78","name":"Other Show"}]"#),
            "get_series" => Reply::status(404),
            "get_series_info" => Reply::text(
                200,
                r#"{"info":{},"episodes":{"1":[{"id":"9001","episode_num":1,"title":"Pilot","container_extension":"mp4"},{"id":"9002","episode_num":2,"title":"Two"}],"2":[{"id":"9101","episode_num":1,"title":"Back"}]}}"#,
            ),
            _ => Reply::text(200, "[]"),
        }
    }
}

fn xtream_spec(server: &TestServer, password: &str) -> SourceSpec {
    SourceSpec::Xtream {
        account: XtreamAccount { base: Url::parse(&server.url("/")).unwrap(), username: "u".into(), password: password.into() },
        profile: RequestProfile::default(),
        secret_headers: vec![],
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn xtream_sections_import_and_episodes_load_on_demand() {
    let f = fixture();
    let server = TestServer::start(xtream_server(true, true)).await;
    let spec = xtream_spec(&server, "pw");
    let (r, events) = run(&f, &spec).await;
    let report = r.unwrap();
    assert_eq!(report.strategy, "xtream");
    assert_eq!((report.summary.channels, report.summary.movies, report.summary.series), (3000, 800, 2));
    assert_eq!(report.summary.categories, 4);
    let last = events.lock().unwrap().iter().rev().find(|e| !e.sections.is_empty()).cloned().unwrap();
    assert!(last.sections.iter().all(|s| s.state == "ready"), "{:?}", last.sections);
    let names: Vec<String> = f.db.with_conn(|c| {
        let mut s = c.prepare("SELECT name FROM categories ORDER BY name")?;
        let rows = s.query_map([], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
        Ok(rows)
    }).unwrap();
    assert_eq!(names, vec!["Action", "Drama", "News", "Sports"]);
    assert_eq!(count(&f, "SELECT count(*) FROM channel_variants WHERE locator LIKE '%pw%'"), 0);

    let client = net::build_client().unwrap();
    let n = import::load_series_episodes(&f.db, &client, &spec, &f.playlist, "77", &CancellationToken::new()).await.unwrap();
    assert_eq!(n, 3);
    let series_id = f.db.with_conn(|c| Ok(c.query_row("SELECT series_id FROM series_sources WHERE source_id = '77'", [], |r| r.get::<_, i64>(0))?)).unwrap();
    let detail = f.db.with_conn(|c| query::series_detail(c, crate::ids::SeriesId(series_id))).unwrap();
    assert_eq!(detail.seasons.len(), 2);
    assert_eq!(detail.seasons[0].episodes.len(), 2);
    assert_eq!(count(&f, "SELECT episodes_loaded FROM series_sources WHERE source_id = '77'"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn xtream_refresh_rewrites_only_the_sections_that_changed() {
    let f = fixture();
    let films = Arc::new(std::sync::atomic::AtomicUsize::new(800));
    let n = Arc::clone(&films);
    let base = xtream_server(true, true);
    let server = TestServer::start(move |r| {
        if r.query_param("action").as_deref() == Some("get_vod_streams") {
            let items: Vec<String> = (0..n.load(std::sync::atomic::Ordering::Relaxed))
                .map(|i| format!(r#"{{"name":"Film {i} (2001)","stream_id":"{}","category_id":"10","container_extension":"mkv"}}"#, 5000 + i))
                .collect();
            return Reply::text(200, &format!("[{}]", items.join(",")));
        }
        base(r)
    })
    .await;
    let spec = xtream_spec(&server, "pw");
    run(&f, &spec).await.0.unwrap();
    let client = net::build_client().unwrap();
    assert_eq!(import::load_series_episodes(&f.db, &client, &spec, &f.playlist, "77", &CancellationToken::new()).await.unwrap(), 3);
    let gen = active_generation(&f);

    // Nothing changed: no new generation, the loaded episodes are still there.
    let (r, events) = run(&f, &spec).await;
    r.unwrap();
    assert_eq!(active_generation(&f), gen);
    let last = events.lock().unwrap().iter().rev().find(|e| !e.sections.is_empty()).cloned().unwrap();
    assert!(last.sections.iter().all(|s| s.state == "unchanged"), "{:?}", last.sections);

    // Only the films changed: they are rewritten, live and series keep their rows.
    films.store(810, std::sync::atomic::Ordering::Relaxed);
    let live_ids = count(&f, "SELECT sum(id) FROM channel_variants");
    let report = run(&f, &spec).await.0.unwrap();
    assert!(active_generation(&f) > gen);
    assert_eq!((report.summary.channels, report.summary.movies, report.summary.series), (3000, 810, 2));
    assert_eq!(count(&f, "SELECT sum(id) FROM channel_variants"), live_ids, "channel rows kept, not rewritten");
    assert_eq!(count(&f, "SELECT count(*) FROM episode_variants e JOIN playlists p ON e.generation = p.active_generation"), 3, "loaded episodes kept");
    assert_eq!(count(&f, "SELECT count(*) FROM categories c JOIN playlists p ON c.generation = p.active_generation"), 4);
    assert_eq!(count(&f, "SELECT count(*) FROM movie_variants"), 810, "old films deleted");
    assert_eq!(visible_channels(&f), 3000);
}

#[tokio::test(flavor = "multi_thread")]
async fn skipped_sections_are_neither_downloaded_nor_stored() {
    let only_live = ImportOptions { sections: super::Sections { live: true, movies: false, series: false }, ..ImportOptions::default() };

    // Xtream: the movie and series lists are never requested.
    let f = fixture();
    let server = TestServer::start(xtream_server(true, true)).await;
    let (r, events) = run_with(&f, &xtream_spec(&server, "pw"), &CancellationToken::new(), only_live).await;
    let report = r.unwrap();
    assert_eq!((report.summary.channels, report.summary.movies, report.summary.series), (3000, 0, 0));
    let actions: Vec<String> = server.requests().iter().filter_map(|r| r.query_param("action")).collect();
    assert!(actions.iter().all(|a| !a.contains("vod") && !a.contains("series")), "{actions:?}");
    let last = events.lock().unwrap().iter().rev().find(|e| !e.sections.is_empty()).cloned().unwrap();
    assert_eq!(last.sections.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["Live"]);

    // M3U: one file holds everything; only the chosen kinds are stored.
    let f = fixture();
    let server = TestServer::start(|r| match r.path.as_str() {
        "/player_api.php" => Reply::status(404),
        _ => Reply::text(200, &panel_playlist("http://cdn.example", 40, 25, 6)),
    })
    .await;
    let no_live = ImportOptions { sections: super::Sections { live: false, movies: true, series: true }, ..ImportOptions::default() };
    let report = run_with(&f, &m3u_spec(&server.url("/list.m3u")), &CancellationToken::new(), no_live).await.0.unwrap();
    assert_eq!((report.summary.channels, report.summary.movies, report.summary.episodes), (0, 25, 6));

    // Nothing chosen is refused before any request.
    let f = fixture();
    let none = ImportOptions { sections: super::Sections { live: false, movies: false, series: false }, ..ImportOptions::default() };
    let r = run_with(&f, &m3u_spec(&server.url("/list.m3u")), &CancellationToken::new(), none).await.0;
    assert!(matches!(r, Err(AppError::InvalidInput(_))), "{r:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn xtream_section_failure_warns_on_first_import_and_keeps_the_section_on_refresh() {
    let f = fixture();
    let ok = TestServer::start(xtream_server(true, true)).await;
    let broken = TestServer::start(xtream_server(false, true)).await;

    let first = fixture();
    let report = run(&first, &xtream_spec(&broken, "pw")).await.0.unwrap();
    assert_eq!((report.summary.channels, report.summary.series), (3000, 0));
    assert!(report.warnings.iter().any(|w| w.contains("Series")), "{:?}", report.warnings);
    let err: Option<String> = first.db.with_conn(|c| Ok(c.query_row("SELECT sync_error FROM playlists", [], |r| r.get(0))?)).unwrap();
    assert!(err.unwrap_or_default().contains("Series"));

    run(&f, &xtream_spec(&ok, "pw")).await.0.unwrap();
    let active = |table: &str| count(&f, &format!("SELECT count(*) FROM {table} t JOIN playlists p ON p.id = t.playlist_id AND t.generation = p.active_generation"));
    let series_categories = "categories t JOIN playlists p ON p.id = t.playlist_id AND t.generation = p.active_generation AND t.kind = 'series'";
    let before = (active("series_sources"), count(&f, &format!("SELECT count(*) FROM {series_categories}")));
    assert!(before.0 == 2 && before.1 > 0, "{before:?}");
    let gen = |f: &Fixture| count(f, "SELECT active_generation FROM playlists");
    let old = gen(&f);

    // Series fails this time: Live is refreshed, Series keeps its previous list.
    let report = run(&f, &xtream_spec(&broken, "pw")).await.0.unwrap();
    assert!(gen(&f) > old, "the refresh was published");
    assert!(report.warnings.iter().any(|w| w.contains("Series") && w.contains("previous list")), "{:?}", report.warnings);
    assert_eq!((report.summary.channels, report.summary.series), (3000, 2));
    assert_eq!((active("series_sources"), count(&f, &format!("SELECT count(*) FROM {series_categories}"))), before);
    assert_eq!(count(&f, "SELECT count(*) FROM series_sources"), 2, "no stale generation left");
    assert_eq!(visible_channels(&f), 3000);
}

#[tokio::test(flavor = "multi_thread")]
async fn xtream_bad_password_and_unusable_api() {
    let f = fixture();
    let server = TestServer::start(xtream_server(true, true)).await;
    let r = run(&f, &xtream_spec(&server, "wrong")).await.0;
    assert!(matches!(r, Err(AppError::Unauthorized(_))), "{r:?}");
    assert_eq!(visible_channels(&f), 0);

    // API authenticates but the lists are unreadable: fall back to the account playlist.
    let degraded = TestServer::start(xtream_server(true, false)).await;
    let report = run(&f, &xtream_spec(&degraded, "pw")).await.0.unwrap();
    assert_eq!(report.strategy, "xtream-m3u");
    assert_eq!((report.summary.channels, report.summary.movies), (10, 2));
    assert!(!report.warnings.is_empty());
    let get = degraded.request("/get.php").unwrap();
    assert_eq!(get.query_param("type").as_deref(), Some("m3u_plus"));
}

/* ------------------------------------------------------------------ guide */

fn xmltv_time(ms: i64) -> String {
    // Seconds since epoch → YYYYMMDDhhmmss +0000 (civil-from-days, H. Hinnant).
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}{:02}{:02}{:02} +0000", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn guide_xml(now: i64, titles: &[&str]) -> Vec<u8> {
    let mut xml = String::from("<?xml version=\"1.0\"?><tv><channel id=\"one.tv\"/>");
    for (i, t) in titles.iter().enumerate() {
        let start = now + i as i64 * 3_600_000;
        xml += &format!(
            "<programme channel=\"ONE.tv\" start=\"{}\" stop=\"{}\"><title>{t}</title></programme>",
            xmltv_time(start),
            xmltv_time(start + 3_600_000)
        );
    }
    // Far outside the window, and for a channel the playlist does not carry.
    xml += &format!("<programme channel=\"one.tv\" start=\"{}\"><title>Old</title></programme>", xmltv_time(now - 30 * 86_400_000));
    xml += &format!("<programme channel=\"zzz\" start=\"{}\"><title>Other</title></programme></tv>", xmltv_time(now));
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut gz, xml.as_bytes()).unwrap();
    gz.finish().unwrap()
}

#[tokio::test]
async fn guide_import_streams_replaces_and_survives_failure() {
    use super::guide::{self, GuideRequest};
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64 / 3_600_000 * 3_600_000;
    let state = Arc::new(Mutex::new((200u16, guide_xml(now, &["A", "B", "C"]))));
    let shared = Arc::clone(&state);
    let server = TestServer::start(move |r| match r.path.as_str() {
        "/list.m3u" => Reply::text(200, "#EXTM3U url-tvg=\"/guide.xml.gz\"\n#EXTINF:-1 tvg-id=\"one.tv\",One\nhttp://h/1.ts\n#EXTINF:-1,No guide\nhttp://h/2.ts\n"),
        "/guide.xml.gz" => {
            let (status, body) = shared.lock().unwrap().clone();
            Reply::bytes(status, body)
        }
        _ => Reply::status(404),
    })
    .await;
    let f = fixture();
    let spec = m3u_spec(&server.url("/list.m3u"));
    run(&f, &spec).await.0.unwrap();
    // The playlist header names a relative guide; point it at the server.
    let guide_url = server.url("/guide.xml.gz");
    f.db.with_conn(|c| Ok(c.execute("UPDATE playlists SET epg_url = ?1", [&guide_url])?)).unwrap();

    let client = net::build_client().unwrap();
    let go = |cancel: CancellationToken| {
        let (db, client, playlist, spec) = (f.db.clone(), client.clone(), f.playlist.clone(), spec.clone());
        async move {
            guide::run(GuideRequest { db: &db, client: &client, playlist: &playlist, spec: &spec, cancel: &cancel, progress: Arc::new(|_| {}) }).await
        }
    };
    let titles = |f: &Fixture| -> Vec<String> {
        f.db.with_conn(|c| {
            let mut s = c.prepare("SELECT title FROM epg_programs WHERE epg_channel = 'one.tv' ORDER BY start_ms")?;
            let rows = s.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .unwrap()
    };

    let report = go(CancellationToken::new()).await.unwrap().unwrap();
    assert_eq!(titles(&f), ["A", "B", "C"], "stored under the playlist's spelling, window applied");
    assert_eq!((report.stats.kept, report.stats.other_channels, report.stats.outside_window, report.channels_wanted), (3, 1, 1, 1));
    let status: (String, Option<i64>) =
        f.db.with_conn(|c| Ok(c.query_row("SELECT epg_status, epg_synced_at FROM playlists", [], |r| Ok((r.get(0)?, r.get(1)?)))?)).unwrap();
    assert_eq!(status.0, "ok");
    assert!(status.1.is_some());

    // The provider drops "C": the next run removes it.
    *state.lock().unwrap() = (200, guide_xml(now, &["A", "B2"]));
    let report = go(CancellationToken::new()).await.unwrap().unwrap();
    assert_eq!(titles(&f), ["A", "B2"]);
    assert_eq!(report.removed, 1);

    // A failing run keeps the previous guide and records the error.
    *state.lock().unwrap() = (500, Vec::new());
    assert!(go(CancellationToken::new()).await.is_err());
    assert_eq!(titles(&f), ["A", "B2"]);
    let (st, err): (String, Option<String>) =
        f.db.with_conn(|c| Ok(c.query_row("SELECT epg_status, epg_error FROM playlists", [], |r| Ok((r.get(0)?, r.get(1)?)))?)).unwrap();
    assert_eq!(st, "error");
    assert!(err.unwrap().contains("500"));

    // Cancelled before it starts: nothing changes, status restored.
    *state.lock().unwrap() = (200, guide_xml(now, &["X"]));
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(go(cancel).await, Err(AppError::Cancelled)));
    assert_eq!(titles(&f), ["A", "B2"]);
    let st: String = f.db.with_conn(|c| Ok(c.query_row("SELECT epg_status FROM playlists", [], |r| r.get(0))?)).unwrap();
    assert_eq!(st, "error");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_refresh_updates_stale_sources_one_at_a_time() {
    use crate::jobs::JobService;
    use crate::sources::service::SourceService;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64 / 3_600_000 * 3_600_000;
    let guide = guide_xml(now, &["Morning", "Noon"]);
    let server = TestServer::start(move |r| match r.path.as_str() {
        "/list.m3u" => Reply::text(200, "#EXTM3U\n#EXTINF:-1 tvg-id=\"one.tv\",One\nhttp://h/1.ts\n"),
        "/guide.xml.gz" => Reply::bytes(200, guide.clone()),
        _ => Reply::status(404),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("t.db")).unwrap();
    let vault: Arc<dyn connections::SecretVault> = Arc::new(MemoryVault::default());
    let input = ProviderInput { kind: ProviderKind::M3u, name: "Bg".into(), config: json!({ "url": server.url("/list.m3u") }), secret: None };
    let playlist = db.with_conn(|c| connections::create(c, vault.as_ref(), &input)).unwrap().playlists[0].id.clone();
    let guide_url = server.url("/guide.xml.gz");

    let sources = SourceService::new(db.clone(), Arc::clone(&vault)).unwrap();
    let due = sources.due_for_refresh(3600).await.unwrap();
    assert_eq!((due.len(), due[0].catalog, due[0].guide), (1, true, false), "never imported; no guide known yet");

    let jobs = JobService::new(db.clone(), 2);
    {
        let svc = Arc::clone(&sources);
        jobs.register(super::service::IMPORT_JOB, move |ctx| Arc::clone(&svc).run_job(ctx));
        let svc = Arc::clone(&sources);
        jobs.register(super::guide::GUIDE_JOB, move |ctx| Arc::clone(&svc).run_guide_job(ctx));
    }
    jobs.start();
    // The playlist header names no guide here; set it as the import would.
    db.with_conn(|c| Ok(c.execute("UPDATE playlists SET epg_url = ?1", [&guide_url])?)).unwrap();

    let stop = CancellationToken::new();
    let task = tokio::spawn(Arc::clone(&sources).background_refresh(
        Arc::clone(&jobs),
        std::time::Duration::from_millis(10),
        std::time::Duration::from_secs(3600),
        stop.clone(),
    ));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let synced: (Option<i64>, Option<i64>) = db
            .with_conn(|c| Ok(c.query_row("SELECT last_sync_at, epg_synced_at FROM playlists WHERE id = ?1", [&playlist], |r| Ok((r.get(0)?, r.get(1)?)))?))
            .unwrap();
        if synced.0.is_some() && synced.1.is_some() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "background refresh did not finish: {synced:?}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    stop.cancel();
    task.await.unwrap();
    assert_eq!(server.hits("/list.m3u"), 1);
    assert_eq!(server.hits("/guide.xml.gz"), 1, "the catalog refresh queued the guide");
    let programmes: i64 = db.with_conn(|c| Ok(c.query_row("SELECT count(*) FROM epg_programs", [], |r| r.get(0))?)).unwrap();
    assert_eq!(programmes, 2);
    assert!(sources.due_for_refresh(3600).await.unwrap().is_empty(), "fresh sources are left alone");
    let due = sources.due_for_refresh(-10).await.unwrap();
    assert_eq!((due[0].catalog, due[0].guide), (true, true));
}

/// Regression: a source without a guide, or whose channels name none, stayed
/// "waiting" for its guide, and the sources after it were never refreshed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_without_a_guide_does_not_hold_up_the_next_one() {
    use crate::jobs::JobService;
    use crate::sources::guide::GuidePhase;
    use crate::sources::service::SourceService;
    let server = TestServer::start(|r| match r.path.as_str() {
        "/none.m3u" => Reply::text(200, "#EXTM3U\n#EXTINF:-1,One\nhttp://h/1.ts\n"),
        // A guide is offered, but no channel says which one it is in it.
        "/unnamed.m3u" => Reply::text(200, "#EXTM3U x-tvg-url=\"http://127.0.0.1:9/guide.xml\"\n#EXTINF:-1,Two\nhttp://h/2.ts\n"),
        "/last.m3u" => Reply::text(200, "#EXTM3U\n#EXTINF:-1,Three\nhttp://h/3.ts\n"),
        _ => Reply::status(404),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("t.db")).unwrap();
    let vault: Arc<dyn connections::SecretVault> = Arc::new(MemoryVault::default());
    for list in ["/none.m3u", "/unnamed.m3u", "/last.m3u"] {
        let input = ProviderInput { kind: ProviderKind::M3u, name: list.into(), config: json!({ "url": server.url(list) }), secret: None };
        db.with_conn(|c| connections::create(c, vault.as_ref(), &input)).unwrap();
    }
    let sources = SourceService::new(db.clone(), Arc::clone(&vault)).unwrap();
    let jobs = JobService::new(db.clone(), 2);
    {
        let svc = Arc::clone(&sources);
        jobs.register(super::service::IMPORT_JOB, move |ctx| Arc::clone(&svc).run_job(ctx));
        let svc = Arc::clone(&sources);
        jobs.register(super::guide::GUIDE_JOB, move |ctx| Arc::clone(&svc).run_guide_job(ctx));
    }
    jobs.start();
    let stop = CancellationToken::new();
    let first = std::time::Duration::from_millis(10);
    let task = tokio::spawn(Arc::clone(&sources).background_refresh(Arc::clone(&jobs), first, std::time::Duration::from_secs(3600), stop.clone()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let done = sources.guide_progress().iter().filter(|g| g.phase == GuidePhase::Ready).count();
        if server.hits("/last.m3u") == 1 && done == 3 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "still waiting: {:?}", sources.guide_progress());
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    stop.cancel();
    task.await.unwrap();
}

/// A first import that finds nothing says so, instead of "Ready".
#[tokio::test]
async fn an_empty_playlist_is_not_a_success() {
    let server = TestServer::start(|_| Reply::text(200, "#EXTM3U\n")).await;
    let f = fixture();
    let (r, _) = run(&f, &m3u_spec(&server.url("/list.m3u"))).await;
    assert!(r.unwrap_err().to_string().contains("no channels, movies or series"));
    let status: String = f.db.with_conn(|c| Ok(c.query_row("SELECT sync_status FROM playlists", [], |r| r.get(0))?)).unwrap();
    assert_eq!(status, "error");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_sources_import_at_the_same_time() {
    // Regression: adding two sources at once ran both first imports together;
    // a deferred transaction that had to upgrade to a writer failed with
    // "database is locked" instead of waiting its turn.
    let list = |prefix: &str| {
        let mut s = String::from("#EXTM3U\n");
        for i in 0..6000 {
            s += &format!("#EXTINF:-1 group-title=\"G{}\",{prefix} Channel {i}\nhttp://h/{prefix}{i}.ts\n", i % 30);
        }
        s
    };
    let (a, b) = (list("A"), list("B"));
    let server = TestServer::start(move |r| match r.path.as_str() {
        "/a.m3u" => Reply::text(200, &a).chunked(),
        "/b.m3u" => Reply::text(200, &b).chunked(),
        _ => Reply::status(404),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("t.db")).unwrap();
    let vault = MemoryVault::default();
    let mk = |name: &str| {
        let input = ProviderInput { kind: ProviderKind::M3u, name: name.into(), config: json!({}), secret: None };
        db.with_conn(|c| connections::create(c, &vault, &input)).unwrap().playlists[0].id.clone()
    };
    let (pa, pb) = (mk("A"), mk("B"));
    let client = net::build_client().unwrap();
    let opts = ImportOptions { batch_rows: 200, first_batch_rows: 50, ..ImportOptions::default() };
    let (sa, sb) = (m3u_spec(&server.url("/a.m3u")), m3u_spec(&server.url("/b.m3u")));
    let cancel = CancellationToken::new();
    let req = |playlist, spec| ImportRequest { db: &db, client: &client, playlist, spec, cancel: &cancel, progress: Arc::new(|_| {}), options: opts };
    let (ra, rb) = tokio::join!(import::run(req(&pa, &sa)), import::run(req(&pb, &sb)));
    assert_eq!(ra.unwrap().summary.channels, 6000);
    assert_eq!(rb.unwrap().summary.channels, 6000);
}

/* ------------------------------------------------------------- live TV */

fn programme(channel: &str, title: &str, start: i64, end: i64) -> String {
    format!("<programme channel=\"{channel}\" start=\"{}\" stop=\"{}\"><title>{title}</title></programme>", xmltv_time(start), xmltv_time(end))
}

fn channel_of(f: &Fixture, epg: &str) -> i64 {
    f.db.with_conn(|c| Ok(c.query_row("SELECT channel_id FROM channel_variants WHERE epg_id = ?1", [epg], |r| r.get(0))?)).unwrap()
}

fn titles_of(rows: &[crate::catalog::guide::ProgramView]) -> Vec<&str> {
    rows.iter().map(|p| p.title.as_str()).collect()
}

const MIN: i64 = 60_000;

#[tokio::test(flavor = "multi_thread")]
async fn xtream_guide_feeds_now_next_and_time_correction() {
    use super::guide::{self, GuideRequest};
    use crate::catalog::guide as g;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64 / 1000 * 1000;
    let xml = format!(
        "<?xml version=\"1.0\"?><tv><channel id=\"l1\"><display-name>Live 1</display-name></channel><channel id=\"l2\"/>{}{}{}{}</tv>",
        programme("l1", "Now on one", now - 30 * MIN, now + 30 * MIN),
        programme("l1", "Next on one", now + 30 * MIN, now + 90 * MIN),
        programme("l2", "Earlier on two", now - 120 * MIN, now - 60 * MIN),
        programme("l2", "Later on two", now + 120 * MIN, now + 180 * MIN),
    );
    let base = xtream_server(true, true);
    let server = TestServer::start(move |r| {
        if r.path == "/xmltv.php" {
            // The provider checks the account like any other request.
            return if r.query_param("username").as_deref() == Some("u") && r.query_param("password").as_deref() == Some("pw") {
                Reply::text(200, &xml)
            } else {
                Reply::status(401)
            };
        }
        base(r)
    })
    .await;
    let f = fixture();
    let spec = xtream_spec(&server, "pw");
    run(&f, &spec).await.0.unwrap();
    let client = net::build_client().unwrap();
    let cancel = CancellationToken::new();
    let report = guide::run(GuideRequest { db: &f.db, client: &client, playlist: &f.playlist, spec: &spec, cancel: &cancel, progress: Arc::new(|_| {}) })
        .await
        .unwrap()
        .unwrap();
    assert_eq!((report.stats.kept, report.stats.channels), (4, 2));
    assert_eq!(count(&f, "SELECT count(*) FROM epg_channels WHERE display_name = 'Live 1'"), 1, "guide channels recorded for mapping");

    let (one, two) = (channel_of(&f, "l1"), channel_of(&f, "l2"));
    let nn = f.db.with_conn(|c| g::now_next(c, &[one, two], now)).unwrap();
    assert_eq!(nn[0].now.as_ref().map(|p| p.title.as_str()), Some("Now on one"));
    assert_eq!(nn[0].next.as_ref().map(|p| p.title.as_str()), Some("Next on one"));
    assert!(nn[1].now.is_none(), "nothing airs on two right now");
    assert_eq!(nn[1].next.as_ref().map(|p| p.title.as_str()), Some("Later on two"));
    assert!(!nn[0].now.as_ref().unwrap().catchup, "this provider offers no catch-up on the channel");

    // The provider's times are an hour early: correct them.
    f.db.with_conn(|c| g::set_playlist_offset(c, &f.playlist, 60)).unwrap();
    let nn = f.db.with_conn(|c| g::now_next(c, &[one], now)).unwrap();
    assert!(nn[0].now.is_none());
    let next = nn[0].next.as_ref().unwrap();
    assert_eq!((next.title.as_str(), next.start_ms), ("Now on one", now + 30 * MIN));
    assert!(f.db.with_conn(|c| g::set_playlist_offset(c, &f.playlist, 2000)).is_err(), "corrections stay within a day");
}

#[tokio::test(flavor = "multi_thread")]
async fn custom_guides_mapping_reminders_recents_and_order() {
    use super::guide::{self, GuideRequest};
    use crate::catalog::guide as g;
    use crate::catalog::library::{self, LibraryQuery};
    use crate::catalog::SortOrder;
    use crate::ids::ChannelId;
    use crate::userdata::{self, FavoriteTarget, PlayTarget};

    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64 / 1000 * 1000;
    let own = format!(
        "<tv><channel id=\"one.tv\"/>{}{}{}</tv>",
        programme("one.tv", "P-A", now - 180 * MIN, now - 120 * MIN),
        programme("one.tv", "P-B", now - 30 * MIN, now + 30 * MIN),
        programme("one.tv", "P-C", now + 30 * MIN, now + 90 * MIN),
    );
    let custom = Arc::new(Mutex::new(format!(
        "<tv><channel id=\"TWO.TV\"><display-name>Two TV</display-name></channel><channel id=\"extra.ch\"><display-name>Extra Channel</display-name></channel>{}{}{}</tv>",
        programme("TWO.TV", "C-Now", now - 10 * MIN, now + 50 * MIN),
        programme("extra.ch", "X-Now", now - 20 * MIN, now + 40 * MIN),
        programme("extra.ch", "X-Next", now + 40 * MIN, now + 100 * MIN),
    )));
    let served = Arc::clone(&custom);
    let server = TestServer::start(move |r| match r.path.as_str() {
        "/list.m3u" => Reply::text(
            200,
            "#EXTM3U\n#EXTINF:-1 tvg-id=\"one.tv\" catchup=\"shift\" catchup-days=\"2\" group-title=\"News\",One\nhttp://h/1.ts\n#EXTINF:-1 tvg-id=\"two.tv\" group-title=\"News\",Two\nhttp://h/2.ts\n",
        ),
        "/own.xml" => Reply::text(200, &own),
        "/custom.xml" => {
            // Added guides never receive source credentials.
            assert!(r.header("authorization").is_none());
            Reply::text(200, &served.lock().unwrap())
        }
        _ => Reply::status(404),
    })
    .await;
    let f = fixture();
    let spec = m3u_spec(&server.url("/list.m3u"));
    run(&f, &spec).await.0.unwrap();
    let own_url = server.url("/own.xml");
    f.db.with_conn(|c| Ok(c.execute("UPDATE playlists SET epg_url = ?1", [&own_url])?)).unwrap();
    let client = net::build_client().unwrap();
    let cancel = CancellationToken::new();
    guide::run(GuideRequest { db: &f.db, client: &client, playlist: &f.playlist, spec: &spec, cancel: &cancel, progress: Arc::new(|_| {}) })
        .await
        .unwrap();

    let custom_url = server.url("/custom.xml");
    let gid = f.db.with_conn(|c| g::add_guide_source(c, "My guide", &custom_url)).unwrap();
    assert!(f.db.with_conn(|c| g::add_guide_source(c, "", &custom_url)).is_err(), "same address twice");
    assert!(f.db.with_conn(|c| g::add_guide_source(c, "", "ftp://x/y.xml")).is_err());
    let report = guide::run_custom(&f.db, &client, gid, &cancel).await.unwrap();
    assert_eq!((report.stats.kept, report.stats.channels, report.stats.other_channels), (1, 2, 2), "kept only what a channel needs");
    let src = &f.db.with_conn(|c| g::guide_sources(c)).unwrap()[0];
    assert_eq!((src.status.as_str(), src.programmes, src.channels), ("ok", Some(1), Some(2)));

    let (one, two) = (channel_of(&f, "one.tv"), channel_of(&f, "two.tv"));
    let window = (now - 240 * MIN, now + 240 * MIN);
    let grid = |f: &Fixture| f.db.with_conn(|c| g::grid(c, &[one, two], window.0, window.1, now)).unwrap();
    let rows = grid(&f);
    assert_eq!(titles_of(&rows[0].programs), ["P-A", "P-B", "P-C"], "the source's own guide");
    assert_eq!(titles_of(&rows[1].programs), ["C-Now"], "the added guide, matched regardless of case");
    let catchup: Vec<bool> = rows[0].programs.iter().map(|p| p.catchup).collect();
    assert_eq!(catchup, [true, true, false], "catch-up: started, inside the channel's 2 days");
    assert!(!rows[1].programs[0].catchup);

    // Time correction on the added guide, then disabling it.
    f.db.with_conn(|c| g::update_guide_source(c, gid, &g::GuideSourcePatch { offset_min: Some(120), ..Default::default() })).unwrap();
    assert_eq!(grid(&f)[1].programs[0].start_ms, now - 10 * MIN + 120 * MIN);
    f.db.with_conn(|c| g::update_guide_source(c, gid, &g::GuideSourcePatch { offset_min: Some(0), enabled: Some(false), ..Default::default() }))
        .unwrap();
    assert!(grid(&f)[1].programs.is_empty(), "a disabled guide shows nothing");
    f.db.with_conn(|c| g::update_guide_source(c, gid, &g::GuideSourcePatch { enabled: Some(true), ..Default::default() })).unwrap();

    // Mapping a channel to an entry only the added guide lists.
    let found = f.db.with_conn(|c| g::search_guide_channels(c, "extra", 10)).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].epg_channel.as_str(), found[0].display_name.as_deref(), found[0].guide.as_str()), ("extra.ch", Some("Extra Channel"), "My guide"));
    let (playlists, guides) = f.db.with_conn(|c| g::set_mapping(c, ChannelId(one), Some("extra.ch"))).unwrap();
    assert_eq!((playlists.len(), guides), (0, vec![gid]), "the guide that lists the entry is refreshed");
    guide::run_custom(&f.db, &client, gid, &cancel).await.unwrap();
    assert_eq!(titles_of(&grid(&f)[0].programs), ["X-Now", "X-Next"]);
    let ch = f.db.with_conn(|c| library::channels_by_id(c, &[one])).unwrap();
    assert_eq!((ch[0].epg_id.as_deref(), ch[0].epg_mapped), (Some("extra.ch"), true));
    f.db.with_conn(|c| g::set_mapping(c, ChannelId(one), None)).unwrap();
    assert_eq!(titles_of(&grid(&f)[0].programs), ["P-A", "P-B", "P-C"], "back to the provider's guide id");

    // Reminders: upcoming only, toggled, listed with the channel's name.
    let rows = grid(&f);
    let (past, upcoming) = (rows[0].programs[0].id, rows[0].programs[2].id);
    assert!(f.db.with_conn(|c| g::toggle_reminder(c, one, upcoming, now)).unwrap());
    assert!(f.db.with_conn(|c| g::toggle_reminder(c, one, past, now)).is_err());
    let list = f.db.with_conn(|c| g::reminders(c, now)).unwrap();
    assert_eq!((list.len(), list[0].title.as_str(), list[0].channel_name.as_str()), (1, "P-C", "One"));
    assert!(grid(&f)[0].programs[2].reminder);
    let detail = f.db.with_conn(|c| g::program_detail(c, one, upcoming, now)).unwrap().unwrap();
    assert!(detail.program.reminder);
    assert!(!f.db.with_conn(|c| g::toggle_reminder(c, one, upcoming, now)).unwrap());
    assert!(f.db.with_conn(|c| g::reminders(c, now)).unwrap().is_empty());

    // Recently watched: once each, newest first.
    f.db.with_conn(|c| {
        userdata::record_start(c, PlayTarget::Channel(ChannelId(two)), 100)?;
        userdata::record_start(c, PlayTarget::Channel(ChannelId(one)), 200)?;
        userdata::record_start(c, PlayTarget::Channel(ChannelId(two)), 50)?;
        Ok(())
    })
    .unwrap();
    let recent = f.db.with_conn(|c| library::recent_channels(c, 10)).unwrap();
    assert_eq!(recent.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["One", "Two"]);

    // Favourites in the user's order, paged.
    f.db.with_conn(|c| {
        userdata::toggle_favorite(c, FavoriteTarget::Channel(ChannelId(one)))?;
        userdata::toggle_favorite(c, FavoriteTarget::Channel(ChannelId(two)))?;
        g::reorder_favorite_channels(c, &[two, one])
    })
    .unwrap();
    let q = LibraryQuery { favorites_only: true, sort: Some(SortOrder::Custom), limit: Some(1), ..Default::default() };
    let first = f.db.with_conn(|c| library::channels(c, &q)).unwrap();
    assert_eq!(first.items[0].name, "Two");
    let second = f.db.with_conn(|c| library::channels(c, &LibraryQuery { cursor: first.next_cursor.clone(), ..q.clone() })).unwrap();
    assert_eq!(second.items[0].name, "One");
    assert!(second.next_cursor.is_none());

    // Removing the added guide removes its programmes and channel list.
    f.db.with_conn(|c| g::remove_guide_source(c, gid)).unwrap();
    assert!(grid(&f)[1].programs.is_empty());
    assert_eq!(count(&f, "SELECT count(*) FROM epg_channels WHERE guide_id IS NOT NULL"), 0);
}

/* ------------------------------------------------------------ benchmark */

/// Times of one operation over several runs (ms): median and worst.
fn timed<T>(label: &str, runs: usize, mut f: impl FnMut() -> T) -> T {
    let mut times = Vec::with_capacity(runs);
    let mut out = None;
    for _ in 0..runs {
        let t = std::time::Instant::now();
        out = Some(f());
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    println!("BENCH {label:<44} median {:>8.2} ms   max {:>8.2} ms   (n={runs})", times[runs / 2], times[runs - 1]);
    out.unwrap()
}

/// Large-library benchmark, sized like a real panel subscription: imports a
/// playlist and a guide through the real pipeline, then times the queries the
/// interface makes. Run in release:
/// `cargo test --release --lib large_library_benchmark -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "benchmark: run in release with --ignored --nocapture"]
async fn large_library_benchmark() {
    use crate::catalog::library::{self, LibraryQuery};
    use crate::catalog::search::{self, SearchRequest};
    use crate::catalog::{guide as cguide, SortOrder};
    // BENCH_SCALE (default 1) shrinks or grows the library, to see how times scale.
    let scale: f64 = std::env::var("BENCH_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    let n = |v: usize| ((v as f64 * scale) as usize).max(1);
    let (live, movies, episodes) = (n(25_000), n(68_000), n(150_000));
    let (epg_channels, epg_hours) = (n(5_000), 48i64);

    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64 / 3_600_000 * 3_600_000;
    let mut playlist = String::from("#EXTM3U url-tvg=\"/guide.xml\"\n");
    for i in 0..live {
        playlist += &format!(
            "#EXTINF:-1 tvg-id=\"ch{i}.tv\" tvg-logo=\"http://l/{i}.png\" group-title=\"Group {}\",Channel {i} {}\nhttp://cdn.example/live/u/pw/{i}.ts\n",
            i % 60,
            ["News", "Sport", "Movies", "Kids", "Music"][i % 5]
        );
    }
    for i in 0..movies {
        playlist += &format!("#EXTINF:-1 group-title=\"VOD {}\",Movie {i} Title ({})\nhttp://cdn.example/movie/u/pw/{}.mkv\n", i % 40, 1970 + i % 55, 100_000 + i);
    }
    for i in 0..episodes {
        playlist += &format!("#EXTINF:-1 group-title=\"Shows {}\",Show {} S01E{:02}\nhttp://cdn.example/series/u/pw/{}.mp4\n", i % 30, i % 30_000, i / 30_000 + 1, 1_000_000 + i);
    }
    let mut xml = String::from("<?xml version=\"1.0\"?><tv>");
    for c in 0..epg_channels {
        xml += &format!("<channel id=\"ch{c}.tv\"/>");
    }
    for c in 0..epg_channels {
        for h in -6..epg_hours {
            let start = now + h * 3_600_000;
            xml += &format!(
                "<programme channel=\"ch{c}.tv\" start=\"{}\" stop=\"{}\"><title>Programme {c}-{h}</title><desc>Description of programme {h} on channel {c}.</desc></programme>",
                xmltv_time(start),
                xmltv_time(start + 3_600_000)
            );
        }
    }
    xml += "</tv>";
    println!("BENCH playlist {:.1} MB, guide {:.1} MB", playlist.len() as f64 / 1e6, xml.len() as f64 / 1e6);
    let (playlist, xml) = (Arc::new(playlist), Arc::new(xml));
    let server = TestServer::start(move |r| match r.path.as_str() {
        "/list.m3u" => Reply::text(200, &playlist).chunked(),
        "/guide.xml" => Reply::text(200, &xml).chunked(),
        _ => Reply::status(404),
    })
    .await;

    let f = fixture();
    let spec = m3u_spec(&server.url("/list.m3u"));
    let t = std::time::Instant::now();
    let report = run_with(&f, &spec, &CancellationToken::new(), ImportOptions::default()).await.0.unwrap();
    println!(
        "BENCH playlist import                                 total {:>8.0} ms   first rows visible {:?} ms",
        t.elapsed().as_secs_f64() * 1000.0,
        report.first_commit_ms
    );
    let guide_url = server.url("/guide.xml");
    f.db.with_conn(|c| Ok(c.execute("UPDATE playlists SET epg_url = ?1", [&guide_url])?)).unwrap();
    let client = net::build_client().unwrap();
    let t = std::time::Instant::now();
    super::guide::run(super::guide::GuideRequest {
        db: &f.db,
        client: &client,
        playlist: &f.playlist,
        spec: &spec,
        cancel: &CancellationToken::new(),
        progress: Arc::new(|_| {}),
    })
    .await
    .unwrap()
    .unwrap();
    println!("BENCH guide import                                    total {:>8.0} ms", t.elapsed().as_secs_f64() * 1000.0);

    // Warm start: open the populated file (migrations already applied).
    let path = f.db.path().unwrap().to_owned();
    timed("database open (warm)", 5, || Database::open(&path).unwrap());
    let db = f.db.clone();
    let read = |q: &dyn Fn(&rusqlite::Connection) -> AppResult<()>| db.with_reader(|c| q(c)).unwrap();
    let lq = |category: Option<&str>, sort: Option<SortOrder>, search: Option<&str>| LibraryQuery {
        playlist_id: None,
        category: category.map(Into::into),
        sort,
        search: search.map(Into::into),
        favorites_only: false,
        cursor: None,
        limit: Some(100),
    };

    timed("library totals", 20, || read(&|c| library::totals(c, None).map(|_| ())));
    timed("live categories", 20, || read(&|c| library::categories(c, None, crate::catalog::ContentKind::Live).map(|_| ())));
    timed("movie categories", 20, || read(&|c| library::categories(c, None, crate::catalog::ContentKind::Movie).map(|_| ())));
    timed("channels first page", 20, || read(&|c| library::channels(c, &lq(None, None, None)).map(|_| ())));
    timed("channels by name", 20, || read(&|c| library::channels(c, &lq(None, Some(SortOrder::Title), None)).map(|_| ())));
    timed("channels in a category", 20, || read(&|c| library::channels(c, &lq(Some("Group 7"), None, None)).map(|_| ())));
    timed("channels filter text", 20, || read(&|c| library::channels(c, &lq(None, None, Some("sport 12"))).map(|_| ())));
    // Paging deep into the list (the 100th page).
    let mut q = lq(None, None, None);
    for _ in 0..100 {
        let page = db.with_reader(|c| library::channels(c, &q)).unwrap();
        match page.next_cursor {
            Some(cur) => q.cursor = Some(cur),
            None => break,
        }
    }
    timed("channels page 100 (cursor)", 20, || read(&|c| library::channels(c, &q).map(|_| ())));
    timed("movies first page", 20, || read(&|c| library::movies(c, &lq(None, None, None)).map(|_| ())));
    timed("movies by title", 20, || read(&|c| library::movies(c, &lq(None, Some(SortOrder::Title), None)).map(|_| ())));
    timed("movies recently added", 20, || read(&|c| library::movies(c, &lq(None, Some(SortOrder::Recent), None)).map(|_| ())));
    timed("movies in a category", 20, || read(&|c| library::movies(c, &lq(Some("VOD 7"), None, None)).map(|_| ())));
    timed("series first page", 20, || read(&|c| library::series(c, &lq(None, None, None)).map(|_| ())));
    for text in ["mo", "movie 1234", "channel 99", "show 123", "programme 12"] {
        let req = SearchRequest { text: text.into(), groups: vec![], playlist_id: None, limit: None };
        timed(&format!("global search \"{text}\""), 20, || read(&|c| search::search(c, &req, now).map(|_| ())));
    }
    let ids: Vec<i64> = db.with_reader(|c| library::channels(c, &lq(None, None, None))).unwrap().items.iter().take(40).map(|c| c.channel_id.0).collect();
    timed("guide grid, 40 channels, 1 day", 20, || read(&|c| cguide::grid(c, &ids, now - 6 * 3_600_000, now + 30 * 3_600_000, now).map(|_| ())));
    timed("guide now/next, 40 channels", 20, || read(&|c| cguide::now_next(c, &ids, now).map(|_| ())));
    timed("home", 10, || read(&|c| crate::catalog::home::home(c).map(|_| ())));
    timed("discover", 10, || read(&|c| crate::catalog::discover::discover(c).map(|_| ())));
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    println!("BENCH database file {:.1} MB", size as f64 / 1e6);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_parental_lock_hides_locked_categories_everywhere_until_unlocked() {
    use crate::catalog::library::{self, LibraryQuery};
    use crate::catalog::search::{self, SearchRequest};
    use crate::catalog::ContentKind;
    use crate::parental::{self, Attempts, CategoryLock};
    use crate::userdata::{self, FavoriteTarget};

    let f = fixture();
    let version = Arc::new(std::sync::atomic::AtomicUsize::new(70));
    let v = Arc::clone(&version);
    let server = TestServer::start(move |_| Reply::text(200, &panel_playlist("http://cdn.example", v.load(std::sync::atomic::Ordering::Relaxed), 5, 0))).await;
    let spec = m3u_spec(&server.url("/list.m3u"));
    run(&f, &spec).await.0.unwrap();

    let channels = |f: &Fixture| f.db.with_conn(|c| library::channels(c, &LibraryQuery { limit: Some(500), ..LibraryQuery::default() })).unwrap().items;
    let names = |f: &Fixture| channels(f).into_iter().map(|c| c.name).collect::<Vec<_>>();
    let hits = |f: &Fixture, text: &str| {
        f.db.with_conn(|c| search::search(c, &SearchRequest { text: text.into(), groups: vec![], playlist_id: None, limit: Some(20) }, 0)).unwrap()
    };
    assert_eq!(channels(&f).len(), 70);
    let seven = channels(&f).into_iter().find(|c| c.name == "Channel 7").unwrap().channel_id;
    f.db.with_conn(|c| userdata::toggle_favorite(c, FavoriteTarget::Channel(seven))).unwrap();

    // Lock "Group 0" (channels 0, 7, 14, …) and the films, then set a PIN: the lock engages.
    let vault = MemoryVault::default();
    let attempts = Attempts::default();
    let cats = f.db.with_conn(|c| parental::categories(c)).unwrap();
    let lock: Vec<CategoryLock> = cats
        .iter()
        .filter(|c| c.name == "Group 0" || c.kind == "movie")
        .map(|c| CategoryLock { playlist_id: c.playlist_id.clone(), kind: c.kind.clone(), source_id: c.source_id.clone(), locked: true })
        .collect();
    assert_eq!(lock.len(), 2);
    f.db.with_conn(|c| parental::set_locks(c, &lock)).unwrap();
    assert_eq!(channels(&f).len(), 70, "nothing hidden before a PIN engages the lock");
    f.db.with_conn(|c| parental::set_pin(c, &vault, &attempts, None, "2468")).unwrap();

    let check_hidden = |f: &Fixture| {
        let shown = names(f);
        assert_eq!(shown.len(), 60, "library");
        assert!(!shown.iter().any(|n| n == "Channel 7" || n == "Channel 14"));
        let live = f.db.with_conn(|c| library::categories(c, None, ContentKind::Live)).unwrap();
        assert!(!live.iter().any(|c| c.name == "Group 0"), "categories");
        assert!(f.db.with_conn(|c| library::categories(c, None, ContentKind::Movie)).unwrap().is_empty());
        let found = hits(f, "Channel 7");
        assert!(!found.channels.iter().any(|c| c.name == "Channel 7"), "search");
        assert!(hits(f, "Movie").movies.is_empty(), "search: films");
        assert!(f.db.with_conn(|c| userdata::favorites(c)).unwrap().is_empty(), "favourites");
        assert!(f.db.with_conn(|c| library::channels_by_id(c, &[seven.0])).unwrap().is_empty(), "lookups by id");
        assert!(f.db.with_conn(|c| library::resolve(c, library::ItemRef { kind: library::ItemKind::Channel, id: seven.0 }, None)).is_err(), "playback");
        // The list of locks itself is not shown while locked.
        assert!(f.db.with_conn(|c| parental::categories(c)).is_err());
        assert!(f.db.with_conn(|c| parental::set_locks(c, &[])).is_err());
    };
    check_hidden(&f);

    // A refresh with more channels: the new ones in the locked group are hidden too.
    version.store(77, std::sync::atomic::Ordering::Relaxed);
    run(&f, &spec).await.0.unwrap();
    let shown = names(&f);
    assert_eq!(shown.len(), 66);
    assert!(!shown.iter().any(|n| n == "Channel 70"));

    // A wrong PIN changes nothing; the right one shows everything again.
    assert!(f.db.with_conn(|c| parental::unlock(c, &vault, &attempts, "1111")).is_err());
    assert_eq!(names(&f).len(), 66);
    f.db.with_conn(|c| parental::unlock(c, &vault, &attempts, "2468")).unwrap();
    assert_eq!(names(&f).len(), 77);
    assert_eq!(hits(&f, "Movie").movies.len(), 5);
    assert_eq!(f.db.with_conn(|c| userdata::favorites(c)).unwrap().len(), 1);

    // The next start engages it again.
    f.db.with_conn(|c| parental::on_startup(c, &vault)).unwrap();
    assert_eq!(names(&f).len(), 66);
    version.store(70, std::sync::atomic::Ordering::Relaxed);
    run(&f, &spec).await.0.unwrap();
    check_hidden(&f);

    // Changing or removing the PIN needs the current one.
    assert!(f.db.with_conn(|c| parental::set_pin(c, &vault, &attempts, Some("0000"), "1357")).is_err());
    f.db.with_conn(|c| parental::remove_pin(c, &vault, &attempts, "2468")).unwrap();
    assert_eq!(names(&f).len(), 70);
}

#[test]
fn wrong_pins_slow_down_after_five_tries() {
    let db = Database::open_in_memory().unwrap();
    let vault = MemoryVault::default();
    let attempts = crate::parental::Attempts::default();
    db.with_conn(|c| crate::parental::set_pin(c, &vault, &attempts, None, "1234")).unwrap();
    for _ in 0..5 {
        let e = db.with_conn(|c| crate::parental::unlock(c, &vault, &attempts, "9999")).unwrap_err().to_string();
        assert!(e.contains("wrong PIN"), "{e}");
    }
    // Even the right PIN waits now.
    let e = db.with_conn(|c| crate::parental::unlock(c, &vault, &attempts, "1234")).unwrap_err().to_string();
    assert!(e.contains("try again"), "{e}");
    assert!(db.with_conn(|c| crate::parental::set_pin(c, &vault, &attempts, None, "12a4")).is_err(), "digits only");
}

/// Restarting TUNR (fresh in-memory state) neither lifts the wait nor gives
/// new free tries; once the wait is over the right PIN works and resets it.
#[test]
fn wrong_pins_are_remembered_across_restarts() {
    let db = Database::open_in_memory().unwrap();
    let vault = MemoryVault::default();
    db.with_conn(|c| crate::parental::set_pin(c, &vault, &crate::parental::Attempts::default(), None, "1234")).unwrap();
    for _ in 0..5 {
        let restarted = crate::parental::Attempts::default();
        assert!(db.with_conn(|c| crate::parental::unlock(c, &vault, &restarted, "9999")).is_err());
    }
    let restarted = crate::parental::Attempts::default();
    let e = db.with_conn(|c| crate::parental::unlock(c, &vault, &restarted, "1234")).unwrap_err().to_string();
    assert!(e.contains("try again"), "{e}");
    // The wait is over.
    db.with_conn(|c| Ok(c.execute("UPDATE parental_state SET pin_wait_until = 1", [])?)).unwrap();
    db.with_conn(|c| crate::parental::unlock(c, &vault, &restarted, "1234")).unwrap();
    let fails: u32 = db.with_conn(|c| Ok(c.query_row("SELECT pin_fails FROM parental_state", [], |r| r.get(0))?)).unwrap();
    assert_eq!(fails, 0);
}

/// The user's choice for a group wins over the guess, survives refreshes, and
/// is applied even though the playlist itself did not change.
#[tokio::test(flavor = "multi_thread")]
async fn a_groups_chosen_kind_wins_and_applies_to_an_unchanged_playlist() {
    use super::groups;
    use crate::catalog::ContentKind;
    let f = fixture();
    let server = TestServer::start(|_| {
        Reply::text(
            200,
            "#EXTM3U\n#EXTINF:-1 group-title=\"Cinema 24\",Heat (1995)\nhttp://h/live/1.ts\n\
             #EXTINF:-1 group-title=\"News\",News One\nhttp://h/live/2.ts\n",
        )
    })
    .await;
    let spec = m3u_spec(&server.url("/list.m3u"));
    let counts = |f: &Fixture| {
        (
            count(f, "SELECT count(*) FROM channel_variants v JOIN playlists p ON p.id = v.playlist_id AND p.active_generation = v.generation"),
            count(f, "SELECT count(*) FROM movie_variants v JOIN playlists p ON p.id = v.playlist_id AND p.active_generation = v.generation"),
        )
    };
    let chosen = |f: &Fixture| f.db.with_conn(|c| groups::list(c)).unwrap();
    run(&f, &spec).await.0.unwrap();
    assert_eq!(counts(&f), (2, 0), "both look live");
    let list = chosen(&f);
    assert_eq!(list.iter().map(|g| (g.name.as_str(), g.kinds.clone(), g.chosen)).collect::<Vec<_>>(), [
        ("Cinema 24", vec![ContentKind::Live], None),
        ("News", vec![ContentKind::Live], None)
    ]);

    f.db.with_conn(|c| groups::set(c, &f.playlist, "Cinema 24", Some(ContentKind::Movie))).unwrap();
    run(&f, &spec).await.0.unwrap();
    assert_eq!(counts(&f), (1, 1), "the chosen kind is applied");
    assert_eq!(chosen(&f)[0].kinds, [ContentKind::Movie]);
    // The same again: nothing to do, and the choice still holds.
    let generation = count(&f, "SELECT active_generation FROM playlists");
    run(&f, &spec).await.0.unwrap();
    assert_eq!(count(&f, "SELECT active_generation FROM playlists"), generation, "unchanged now");
    assert_eq!(counts(&f), (1, 1));

    f.db.with_conn(|c| groups::set(c, &f.playlist, "Cinema 24", None)).unwrap();
    run(&f, &spec).await.0.unwrap();
    assert_eq!(counts(&f), (2, 0), "back to the guess");
}

/// Refiling a locked group is no way around the parental lock, and the list
/// does not name it while the lock is engaged.
#[tokio::test(flavor = "multi_thread")]
async fn a_refiled_group_stays_locked() {
    use super::groups;
    use crate::catalog::ContentKind;
    use crate::parental;
    let f = fixture();
    let server = TestServer::start(|_| {
        Reply::text(200, "#EXTM3U\n#EXTINF:-1 group-title=\"Adults\",Late Night\nhttp://h/live/1.ts\n#EXTINF:-1 group-title=\"News\",News One\nhttp://h/live/2.ts\n")
    })
    .await;
    let spec = m3u_spec(&server.url("/list.m3u"));
    run(&f, &spec).await.0.unwrap();
    f.db.with_conn(|c| {
        parental::set_locks(c, &[parental::CategoryLock { playlist_id: f.playlist.clone(), kind: "live".into(), source_id: "Adults".into(), locked: true }])?;
        parental::set_engaged(c, true)?;
        groups::set(c, &f.playlist, "Adults", Some(ContentKind::Movie))
    })
    .unwrap();
    run(&f, &spec).await.0.unwrap();
    assert_eq!(count(&f, "SELECT count(*) FROM movie_variants"), 1);
    assert_eq!(count(&f, "SELECT count(*) FROM movies m WHERE NOT EXISTS (SELECT 1 FROM hidden_items h WHERE h.kind = 'movie' AND h.item_id = m.id)"), 0);
    let names: Vec<String> = f.db.with_conn(|c| groups::list(c)).unwrap().into_iter().map(|g| g.name).collect();
    assert_eq!(names, ["News"]);
}

/// Cuts each list short on its first `cuts` requests.
fn cutting_server(cuts: usize) -> impl Fn(&crate::testkit::Request) -> Reply + Send + Sync + 'static {
    let base = xtream_server(true, true);
    let seen = Mutex::new(std::collections::HashMap::<String, usize>::new());
    move |r| {
        let reply = base(r);
        let action = r.query_param("action").unwrap_or_default();
        if !matches!(action.as_str(), "get_live_streams" | "get_vod_streams") {
            return reply;
        }
        let mut seen = seen.lock().unwrap();
        let n = seen.entry(action).or_insert(0);
        *n += 1;
        let at = reply.body.len() / 2;
        if *n <= cuts {
            reply.cut_after(at)
        } else {
            reply
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_cut_short_is_asked_for_again() {
    let f = fixture();
    let server = TestServer::start(cutting_server(2)).await;
    let spec = xtream_spec(&server, "pw");
    // The first import, where rows arrive as they are read.
    let (r, events) = run(&f, &spec).await;
    let report = r.unwrap();
    assert_eq!((report.summary.channels, report.summary.movies, report.summary.series), (3000, 800, 2));
    assert_eq!((report.summary.duplicates, report.warnings.len()), (0, 0), "{:?}", report.warnings);
    assert_eq!(count(&f, "SELECT count(*) FROM channel_variants"), 3000);
    let last = events.lock().unwrap().iter().rev().find(|e| !e.sections.is_empty()).cloned().unwrap();
    assert!(last.sections.iter().all(|s| s.state == "ready"), "{:?}", last.sections);
}

/// Imports a playlist of a million entries over a library that already holds
/// part of it, while the rest of the app keeps writing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "large: run with --ignored --nocapture"]
async fn a_million_entries_import_over_an_existing_library() {
    use std::io::Write;
    let total: usize = std::env::var("BIG_TOTAL").ok().and_then(|v| v.parse().ok()).unwrap_or(1_000_000);
    let write_list = |path: &std::path::Path, live: usize, movies: usize, episodes: usize| {
        let mut w = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        writeln!(w, "#EXTM3U").unwrap();
        let logo = "http://images.example/a/rather/long/address/as/providers/use/them/w600_and_h900_bestv2";
        for i in 0..live {
            writeln!(w, "#EXTINF:-1 tvg-id=\"ch{i}.tv\" tvg-name=\"Channel {i}\" tvg-logo=\"{logo}/{i}.png\" group-title=\"Group {}\",UK: Channel {i} HD\nhttp://cdn.example/live/u/pw/{i}.ts", i % 200).unwrap();
        }
        let langs = ["EN", "FR", "ES", "AR", "GE"];
        for i in 0..movies {
            writeln!(w, "#EXTINF:-1 tvg-name=\"x\" tvg-logo=\"{logo}/{i}.jpg\" group-title=\"VOD {}\",{}| Movie {} ({})\nhttp://cdn.example/movie/u/pw/{}.mkv", i % 300, langs[i % 5], i / 3, 1970 + (i / 3) % 55, 100_000 + i).unwrap();
        }
        for i in 0..episodes {
            let show = i / 24;
            writeln!(w, "#EXTINF:-1 tvg-name=\"x\" tvg-logo=\"{logo}/{show}.jpg\" group-title=\"Shows {}\",{}| Show {} ({}) S{:02} E{:02}\nhttp://cdn.example/series/u/pw/{}.mp4", show % 300, langs[show % 5], show / 3, 1990 + (show / 3) % 35, i % 24 / 12 + 1, i % 12 + 1, 1_000_000 + i).unwrap();
        }
    };
    let f = fixture();
    let (small, big) = (f._dir.path().join("small.m3u"), f._dir.path().join("big.m3u"));
    let part = |n: usize| (n * 3 / 100, n * 17 / 100, n * 80 / 100);
    let (a, b, c) = part(total * 15 / 100);
    write_list(&small, a, b, c);
    let (a, b, c) = part(total);
    write_list(&big, a, b, c);
    println!("BIG file {:.0} MB", std::fs::metadata(&big).unwrap().len() as f64 / 1e6);
    let file = |p: &std::path::Path| SourceSpec::M3u { origin: Origin::File(p.to_owned()), profile: RequestProfile::default(), secret_headers: vec![] };
    run_with(&f, &file(&small), &CancellationToken::new(), ImportOptions::default()).await.0.unwrap();

    let second = f
        .db
        .with_conn(|c| connections::create(c, &MemoryVault::default(), &ProviderInput { kind: ProviderKind::M3u, name: "Big".into(), config: json!({}), secret: None }))
        .unwrap();
    // The app's own small writes meanwhile: how long each waited, and whether it was refused.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (db, halt) = (f.db.clone(), Arc::clone(&stop));
    let other = std::thread::spawn(move || {
        let begun = std::time::Instant::now();
        let (mut longest, mut refused) = (0u128, 0);
        while !halt.load(std::sync::atomic::Ordering::SeqCst) {
            let t = std::time::Instant::now();
            let r = db.with_conn(|c| Ok(c.execute("UPDATE parental_state SET pin_fails = 0", [])?));
            if t.elapsed().as_millis() > 700 {
                println!("BIG waited {} ms, {:.0} s in", t.elapsed().as_millis(), begun.elapsed().as_secs_f64());
            }
            longest = longest.max(t.elapsed().as_millis());
            refused += usize::from(r.is_err());
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        (longest, refused)
    });
    let g = Fixture { _dir: tempfile::tempdir().unwrap(), db: f.db.clone(), playlist: second.playlists[0].id.clone() };
    let t = std::time::Instant::now();
    let (r, events) = run_with(&g, &file(&big), &CancellationToken::new(), ImportOptions::default()).await;
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let (longest, refused) = other.join().unwrap();
    println!("BIG import {:.1} s: {:?}", t.elapsed().as_secs_f64(), r.as_ref().map(|r| r.elapsed_ms));
    println!("BIG other writes: longest wait {longest} ms, refused {refused}");
    println!("BIG last phase {:?}", events.lock().unwrap().last().map(|e| (e.phase, e.message.clone())));
    println!("BIG still to index: {}", count(&f, "SELECT count(*) FROM search_deferred"));
    for (what, sql) in [
        ("episodes", "SELECT count(*) FROM episodes"), ("indexed episodes", "SELECT count(*) FROM episode_search"),
        ("titles", "SELECT (SELECT count(*) FROM channels) + (SELECT count(*) FROM movies) + (SELECT count(*) FROM series)"), ("indexed titles", "SELECT count(*) FROM search_index"),
    ] {
        println!("BIG {what}: {}", count(&f, sql));
    }
    r.unwrap();
}
