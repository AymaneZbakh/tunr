//! Stage 10 tests: scheduling, cancellation, recovery and resource limits,
//! against a local HTTP server (no real provider is contacted).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::broker::{Broker, Use};
use super::downloads::{self, DownloadState};
use super::recordings::{self, RecordingRequest, RecordingState};
use super::*;
use crate::catalog::epg::{self, ProgramIn};
use crate::catalog::write::replace_playlist;
use crate::catalog::{CatalogBatch, ChannelIn, ClassSource, MovieIn};
use crate::connections::{self, MemoryVault, ProviderInput, ProviderKind, SecretVault};
use crate::ids::PlaylistId;
use crate::playback::request::StreamRequest;
use crate::testkit::{Reply, Request, TestServer};

/* ------------------------------------------------------------------ setup */

struct Env {
    _dir: tempfile::TempDir,
    db: Database,
    media: Arc<MediaService>,
    playlist: PlaylistId,
    provider: String,
    server: TestServer,
    root: PathBuf,
}

fn channel(id: &str, name: &str, url: String, epg: Option<&str>) -> ChannelIn {
    ChannelIn {
        source_id: id.into(),
        name: name.into(),
        number: None,
        category: None,
        logo: None,
        epg_id: epg.map(Into::into),
        catchup_days: 0,
        locator: json!({"type": "url", "url": url}),
        raw: json!({}),
        class_source: ClassSource::Default,
    }
}

fn movie(id: &str, title: &str, url: String) -> MovieIn {
    MovieIn {
        source_id: id.into(),
        title: title.into(),
        year: Some(1995),
        category: None,
        poster: None,
        overview: None,
        rating: None,
        runtime_min: None,
        added_at: None,
        container: None,
        locator: json!({"type": "url", "url": url}),
        raw: json!({}),
        class_source: ClassSource::Default,
    }
}

/// A source whose streams live on a local test server. Saving is allowed
/// unless `allow` is false.
async fn env(allow: bool, handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Env {
    env_with(allow, None, handler).await
}

/// Like [`env`], with the source's stored secret (e.g. secret headers).
async fn env_with(allow: bool, secret: Option<serde_json::Value>, handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("t.db")).unwrap();
    let vault: Arc<dyn SecretVault> = Arc::new(MemoryVault::default());
    let input = ProviderInput { kind: ProviderKind::M3u, name: "Local".into(), config: json!({"path": "C:/none.m3u"}), secret };
    let view = db.with_conn(|c| connections::create(c, vault.as_ref(), &input)).unwrap();
    let playlist = view.playlists[0].id.clone();
    let provider: String = db.with_conn(|c| Ok(c.query_row("SELECT id FROM providers", [], |r| r.get(0))?)).unwrap();
    let server = TestServer::start(handler).await;
    let batch = CatalogBatch {
        channels: vec![
            channel("c1", "News One", server.url("/live/1.ts"), Some("news.one")),
            channel("c2", "Sport HLS", server.url("/hls/index.m3u8"), None),
            channel("c3", "Locked", server.url("/enc/index.m3u8"), None),
        ],
        movies: vec![movie("m1", "Heat", server.url("/movie/1.mp4")), movie("m2", "Ronin", server.url("/movie/2.m3u8"))],
        ..CatalogBatch::default()
    };
    db.with_conn(|c| replace_playlist(c, &playlist, &batch, None)).unwrap();
    db.with_conn(|c| set_source_saving(c, &provider, allow, None)).unwrap();
    let sources = crate::sources::service::SourceService::new(db.clone(), vault).unwrap();
    let root = dir.path().join("media");
    let media = MediaService::new(db.clone(), sources, root.clone()).unwrap();
    Env { _dir: dir, db, media, playlist, provider, server, root }
}


fn movie_ref(e: &Env, title: &str) -> ItemRef {
    let id = e.db.with_conn(|c| Ok(c.query_row("SELECT id FROM movies WHERE title = ?1", [title], |r| r.get(0))?)).unwrap();
    ItemRef { kind: ItemKind::Movie, id }
}

fn channel_id(e: &Env, name: &str) -> i64 {
    e.db.with_conn(|c| Ok(c.query_row("SELECT id FROM channels WHERE name = ?1", [name], |r| r.get(0))?)).unwrap()
}

/// Waits until `done` holds (polling), panicking after `secs`.
async fn wait_for(secs: u64, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(secs), "timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Starts queued downloads and waits until `id` is no longer running.
async fn run_downloads(e: &Env, id: i64) -> downloads::DownloadView {
    Arc::clone(&e.media).tick_downloads().await.unwrap();
    wait_for(15, || !e.media.running_downloads().contains(&id)).await;
    e.db.with_conn(|c| downloads::get(c, id)).unwrap()
}

fn content(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

/// A file server that honours `Range: bytes=N-`.
fn ranged(body: &[u8], r: &Request) -> Reply {
    let len = body.len();
    match r.header("range").and_then(|v| v.strip_prefix("bytes=").and_then(|v| v.trim_end_matches('-').parse::<usize>().ok())) {
        Some(start) if start < len => {
            Reply::bytes(206, body[start..].to_vec()).header("Content-Range", &format!("bytes {start}-{}/{len}", len - 1)).header("Content-Type", "video/mp4")
        }
        Some(_) => Reply::status(416),
        None => Reply::bytes(200, body.to_vec()).header("Content-Type", "video/mp4"),
    }
}

/* ----------------------------------------------------------------- broker */

#[test]
fn broker_enforces_limits_and_gives_downloads_way() {
    let b = Arc::new(Broker::default());
    let token = tokio_util::sync::CancellationToken::new();
    let dl = b.acquire("p", Use::Download, Some(2), Some(token.clone())).unwrap();
    let rec = b.acquire("p", Use::Recording, Some(2), None).unwrap();
    assert!(b.acquire("p", Use::Download, Some(2), None).is_err(), "a full source refuses another download");
    assert!(!b.watching());
    // Playback takes the download's connection, never the recording's.
    let play = b.acquire("p", Use::Playback, Some(2), None).unwrap();
    assert!(token.is_cancelled() && dl.was_preempted(), "the download was told to stop");
    assert!(b.watching());
    let busy = b.acquire("p", Use::Tile, Some(2), None).unwrap_err();
    assert_eq!(busy.limit, 2);
    assert!(busy.message().contains("1 playback") && busy.message().contains("1 recording"), "{}", busy.message());
    assert!(!b.would_grant("p", Use::Tile, Some(2)));
    // Other sources and unknown limits are not affected.
    assert!(b.acquire("q", Use::Download, Some(1), None).is_ok());
    let unlimited: Vec<_> = (0..10).map(|_| b.acquire("r", Use::Tile, None, None).unwrap()).collect();
    assert_eq!(unlimited.len(), 10);
    drop(dl); // already released by the preemption: dropping again is harmless
    drop(play);
    drop(rec);
    assert!(b.would_grant("p", Use::Download, Some(2)));
    assert!(b.usage().iter().all(|u| u.provider_id != "p"), "dropped leases free their connection");
}

/* --------------------------------------------------------------- settings */

#[test]
fn media_settings_are_clamped_and_folders_checked() {
    let db = Database::open_in_memory().unwrap();
    let wild = MediaSettings { pad_before_min: 999, pad_after_min: 999, max_downloads: 9, multiview_max: 1, record_minutes: 1, download_dir: Some("  ".into()), ..MediaSettings::default() };
    let saved = db.with_conn(|c| save_settings(c, &wild)).unwrap();
    assert_eq!((saved.pad_before_min, saved.pad_after_min, saved.max_downloads, saved.multiview_max, saved.record_minutes), (60, 120, 3, 2, 5));
    assert_eq!(saved.download_dir, None, "a blank folder means the default");
    assert_eq!(db.with_conn(|c| load_settings(c)).unwrap(), saved);
    assert!(check_folder(Path::new("relative\\folder")).is_err());
    let dir = tempfile::tempdir().unwrap();
    check_folder(&dir.path().join("new").join("deep")).unwrap();
    assert!(dir.path().join("new").join("deep").is_dir());
}

#[test]
fn file_names_are_safe() {
    assert_eq!(safe_file_name("Heat: Director's Cut? <1995>"), "Heat Director's Cut 1995");
    assert_eq!(safe_file_name("con"), "TUNR con");
    assert_eq!(safe_file_name("..."), "TUNR");
    assert_eq!(civil(1_710_102_600), (2024, 3, 10, 20, 30, 0));
}

/* -------------------------------------------------------------- downloads */

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_need_permission_and_a_direct_file() {
    let e = env(false, |_| Reply::status(404)).await;
    let heat = movie_ref(&e, "Heat");
    let err = e.media.download_add(heat, None).await.unwrap_err();
    assert!(err.to_string().contains("Saving is off"), "{err}");
    e.db.with_conn(|c| set_source_saving(c, &e.provider, true, None)).unwrap();
    let d = e.media.download_add(heat, None).await.unwrap();
    assert_eq!(d.state, DownloadState::Queued);
    assert!(e.media.download_add(heat, None).await.is_err(), "one download per title");

    let ronin = e.media.download_add(movie_ref(&e, "Ronin"), None).await.unwrap();
    e.media.download_cancel(d.id).await.unwrap();
    let r = run_downloads(&e, ronin.id).await;
    assert_eq!(r.state, DownloadState::Failed);
    assert!(r.error.unwrap().contains("HLS"), "segmented streams are refused");
    assert_eq!(e.server.hits("/movie/2.m3u8"), 0, "refused before contacting the server");
}

/// Some providers answer 406 to a film asked for otherwise than players do:
/// from its first byte, with the usual spelling of the header names.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_asks_for_a_film_as_the_player_does() {
    let body = content(5_000);
    let served = body.clone();
    let e = env(true, move |r| {
        let spelled = |name: &str| r.headers.iter().any(|(k, _)| k == name);
        if r.header("range").as_deref() != Some("bytes=0-") || !spelled("User-Agent") || !spelled("Accept") {
            return Reply::status(406);
        }
        ranged(&served, r)
    })
    .await;
    let d = e.media.download_add(movie_ref(&e, "Heat"), None).await.unwrap();
    let done = run_downloads(&e, d.id).await;
    assert_eq!(done.state, DownloadState::Completed, "{done:?}");
    assert_eq!(std::fs::read(done.path.unwrap()).unwrap(), body);
}

/// And some do not know ranges at all: they are asked once more without one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_refuses_ranges_is_asked_without_one() {
    for refusal in [406, 416] {
        let body = content(5_000);
        let served = body.clone();
        let e = env(true, move |r| if r.header("range").is_some() { Reply::status(refusal) } else { Reply::bytes(200, served.clone()).header("Content-Type", "video/mp4") }).await;
        let d = e.media.download_add(movie_ref(&e, "Heat"), None).await.unwrap();
        let done = run_downloads(&e, d.id).await;
        assert_eq!(done.state, DownloadState::Completed, "{refusal}: {done:?}");
        assert_eq!(std::fs::read(done.path.unwrap()).unwrap(), body);
    }
    // A server that says no to both is not asked again.
    let e = env(true, |_| Reply::status(406)).await;
    let d = e.media.download_add(movie_ref(&e, "Heat"), None).await.unwrap();
    let r = run_downloads(&e, d.id).await;
    assert_eq!(r.state, DownloadState::Failed);
    assert!(r.error.unwrap().contains("406"));
    assert_eq!(e.server.hits("/movie/1.mp4"), 2, "once with a range, once without");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_resume_with_ranges_and_complete_only_when_whole() {
    let body = content(300_000);
    let served = body.clone();
    let e = env(true, move |r| {
        if r.path != "/movie/1.mp4" {
            return Reply::status(404);
        }
        if r.hit == 0 {
            // The first attempt drops a third of the way in.
            return Reply::bytes(200, served.clone()).header("Content-Type", "video/mp4").cut_after(100_000);
        }
        ranged(&served, r)
    })
    .await;
    let d = e.media.download_add(movie_ref(&e, "Heat"), None).await.unwrap();
    let first = run_downloads(&e, d.id).await;
    assert_eq!(first.state, DownloadState::Queued, "a dropped connection is retried: {first:?}");
    assert_eq!(first.attempts, 1);
    assert!(first.path.is_none());
    let part: String = e.db.with_conn(|c| Ok(c.query_row("SELECT part_path FROM downloads WHERE id = ?1", [d.id], |r| r.get(0))?)).unwrap();
    assert_eq!(std::fs::metadata(&part).unwrap().len(), 100_000, "the partial file is kept");
    assert!(e.db.with_conn(|c| downloads::runnable(c, now_ms() / 1000)).unwrap().is_empty(), "retries wait a little");

    e.db.with_conn(|c| Ok(c.execute("UPDATE downloads SET updated_at = 0", [])?)).unwrap();
    let done = run_downloads(&e, d.id).await;
    assert_eq!(done.state, DownloadState::Completed, "{done:?}");
    assert_eq!(e.server.request("/movie/1.mp4").unwrap().header("range").as_deref(), Some("bytes=100000-"), "resumed, not restarted");
    let path = done.path.clone().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), body, "every byte, in order");
    assert!(path.ends_with("Heat (1995).mp4"), "{path}");
    assert!(Path::new(&path).starts_with(e.root.join("Downloads")));
    assert!(!Path::new(&part).exists(), "the partial file became the download");
    assert!(done.file_exists && done.bytes_done == 300_000 && done.bytes_total == Some(300_000));

    // Removing it can delete the file.
    e.media.download_remove(d.id, true).await.unwrap();
    assert!(!Path::new(&path).exists());
    assert!(e.db.with_conn(|c| downloads::list(c)).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_that_never_arrives_whole_is_never_marked_complete() {
    let body = content(50_000);
    let e = env(true, move |r| match r.path.as_str() {
        // Announces 50 000 bytes, always stops at 20 000, and ignores ranges.
        "/movie/1.mp4" => Reply::bytes(200, body.clone()).cut_after(20_000),
        _ => Reply::status(404),
    })
    .await;
    let d = e.media.download_add(movie_ref(&e, "Heat"), None).await.unwrap();
    let mut last = None;
    for _ in 0..downloads::MAX_ATTEMPTS {
        e.db.with_conn(|c| Ok(c.execute("UPDATE downloads SET updated_at = 0", [])?)).unwrap();
        last = Some(run_downloads(&e, d.id).await);
    }
    let last = last.unwrap();
    assert_eq!(last.state, DownloadState::Failed, "{last:?}");
    assert_eq!(last.attempts, downloads::MAX_ATTEMPTS);
    assert!(last.path.is_none() && !last.file_exists);
    let finished: Vec<_> = std::fs::read_dir(e.root.join("Downloads")).unwrap().flatten().filter(|f| !f.file_name().to_string_lossy().ends_with(".part")).collect();
    assert!(finished.is_empty(), "no file presented as finished");
    // Trying again resets the attempts and resumes the same job.
    e.media.download_resume(d.id).await.unwrap();
    let again = e.db.with_conn(|c| downloads::get(c, d.id)).unwrap();
    assert_eq!((again.state, again.attempts), (DownloadState::Queued, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn playback_takes_a_downloads_connection_and_cancel_cleans_up() {
    let body = content(200_000);
    let e = env(true, move |r| {
        if r.path == "/movie/1.mp4" {
            // Slow to answer, so the download is in flight when playback starts.
            std::thread::sleep(Duration::from_millis(400));
            return ranged(&body, r);
        }
        Reply::status(404)
    })
    .await;
    e.db.with_conn(|c| set_source_saving(c, &e.provider, true, Some(1))).unwrap();
    let d = e.media.download_add(movie_ref(&e, "Heat"), None).await.unwrap();
    Arc::clone(&e.media).tick_downloads().await.unwrap();
    wait_for(5, || e.server.hits("/movie/1.mp4") >= 1).await;
    // One connection: playback takes it from the download.
    e.media.claim_playback(e.playlist.as_str(), &tokio_util::sync::CancellationToken::new()).await.unwrap();
    wait_for(5, || !e.media.running_downloads().contains(&d.id)).await;
    let paused = e.db.with_conn(|c| downloads::get(c, d.id)).unwrap();
    assert_eq!(paused.state, DownloadState::Queued);
    assert!(paused.waiting.unwrap().contains("watching"), "says why it waits");
    assert_eq!(paused.attempts, 0, "making room is not a failure");

    // While playback holds the only connection the download waits.
    let waiting = run_downloads(&e, d.id).await;
    assert_eq!(waiting.state, DownloadState::Queued);
    assert!(waiting.waiting.unwrap().contains("allows 1 connection"));

    // Playback stops: the download runs and is then cancelled mid-flight.
    e.media.release_playback();
    Arc::clone(&e.media).tick_downloads().await.unwrap();
    wait_for(5, || e.server.hits("/movie/1.mp4") >= 2).await;
    e.media.download_cancel(d.id).await.unwrap();
    wait_for(5, || !e.media.running_downloads().contains(&d.id)).await;
    let cancelled = e.db.with_conn(|c| downloads::get(c, d.id)).unwrap();
    assert_eq!(cancelled.state, DownloadState::Cancelled);
    let left: Vec<_> = std::fs::read_dir(e.root.join("Downloads")).map(|d| d.flatten().collect()).unwrap_or_default();
    assert!(left.is_empty(), "cancel removes the partial file: {left:?}");
    assert!(e.media.broker.usage().is_empty(), "every connection was released");
}

#[test]
fn pause_resume_and_recovery_of_queued_downloads() {
    let db = Database::open_in_memory().unwrap();
    db.with_conn(|c| {
        c.execute_batch(
            "INSERT INTO downloads (id, title, state, attempts, updated_at) VALUES
               (1, 'Running', 'downloading', 0, 0), (2, 'Waiting', 'queued', 0, 0),
               (3, 'Retry', 'queued', 2, 1000), (4, 'Done', 'completed', 0, 0);",
        )?;
        assert_eq!(downloads::recover(c)?, 1, "an interrupted download goes back to the queue");
        assert_eq!(downloads::get(c, 1)?.state, DownloadState::Queued);
        // The retry waits 15·2² = 60 s after its last attempt.
        assert_eq!(downloads::runnable(c, 1059)?, vec![1, 2]);
        assert_eq!(downloads::runnable(c, 1060)?, vec![1, 2, 3]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn downloads_are_found_again_when_the_app_folder_moved() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("Heat (1995).mp4"), b"film").unwrap();
    let here = dir.path().join("Here.mp4");
    std::fs::write(&here, b"film").unwrap();
    let db = Database::open_in_memory().unwrap();
    db.with_conn(|c| {
        c.execute(
            "INSERT INTO downloads (id, title, state, path) VALUES (1, 'Heat', 'completed', '/old/app/Heat (1995).mp4'), (2, 'Gone', 'completed', '/old/app/Gone.mp4'), (3, 'Here', 'completed', ?1)",
            [here.to_string_lossy()],
        )?;
        assert_eq!(downloads::relocate(c, dir.path())?, 1);
        assert!(downloads::get(c, 1)?.file_exists);
        assert!(!downloads::get(c, 2)?.file_exists);
        assert_eq!(downloads::get(c, 3)?.path.as_deref(), here.to_str());
        Ok(())
    })
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_is_in_the_version_asked_for() {
    let bodies = [("/movie/en.mp4", content(3000)), ("/movie/fr.mp4", content(5000))];
    let e = env(true, move |r| bodies.iter().find(|(p, _)| *p == r.path).map_or_else(|| Reply::status(404), |(_, b)| ranged(b, r))).await;
    let batch = CatalogBatch {
        movies: vec![movie("en", "EN: Heat (1995)", e.server.url("/movie/en.mp4")), movie("fr", "FR: Heat (1995)", e.server.url("/movie/fr.mp4"))],
        ..CatalogBatch::default()
    };
    e.db.with_conn(|c| replace_playlist(c, &e.playlist, &batch, None)).unwrap();
    let heat = movie_ref(&e, "Heat");
    let versions = e.db.with_conn(|c| crate::catalog::library::variants(c, heat)).unwrap();
    assert_eq!(versions.len(), 2, "one film in two languages");
    for (language, size) in [("fr", 5000), ("en", 3000)] {
        let v = versions.iter().find(|v| v.language.as_deref() == Some(language)).unwrap();
        let d = e.media.download_add(heat, Some(v.id)).await.unwrap();
        let d = run_downloads(&e, d.id).await;
        assert_eq!((d.state, d.bytes_total), (DownloadState::Completed, Some(size)), "{language}: {:?}", d.error);
        e.media.download_remove(d.id, true).await.unwrap();
    }
}

/* ------------------------------------------------------------- recordings */

fn manual(channel: i64, start: i64, end: i64) -> RecordingRequest {
    RecordingRequest { channel_id: channel, program_id: None, title: Some("Match".into()), start_ms: Some(start), end_ms: Some(end), pad_before_min: None, pad_after_min: None }
}

#[tokio::test]
async fn recordings_are_validated_when_scheduled() {
    let e = env(false, |_| Reply::status(404)).await;
    let (one, two) = (channel_id(&e, "News One"), channel_id(&e, "Sport HLS"));
    let s = MediaSettings::default();
    let now = 1_000_000_000_000;
    let h = 3_600_000;
    e.db.with_conn(|c| {
        let err = recordings::schedule(c, &manual(one, now + h, now + 2 * h), &s, now).unwrap_err();
        assert!(err.to_string().contains("Saving is off"), "{err}");
        set_source_saving(c, &e.provider, true, Some(1))?;
        let r = recordings::schedule(c, &manual(one, now + h, now + 2 * h), &s, now)?;
        assert_eq!((r.state, r.pad_before_s, r.title.as_str()), (RecordingState::Scheduled, 0, "Match"));
        let dup = recordings::schedule(c, &manual(one, now + h + 60_000, now + 3 * h), &s, now).unwrap_err();
        assert!(dup.to_string().contains("already being recorded"), "{dup}");
        recordings::schedule(c, &manual(one, now + 2 * h, now + 3 * h), &s, now)?; // back to back
        let full = recordings::schedule(c, &manual(two, now + h, now + 2 * h), &s, now).unwrap_err();
        assert!(full.to_string().contains("allows 1 connection"), "connection limit: {full}");
        set_source_saving(c, &e.provider, true, Some(2))?;
        recordings::schedule(c, &manual(two, now + h, now + 2 * h), &s, now)?;
        assert!(recordings::schedule(c, &manual(two, now - 2 * h, now - h), &s, now).is_err(), "already over");
        assert!(recordings::schedule(c, &manual(two, now + 5 * h, now + 5 * h), &s, now).is_err(), "empty window");
        assert!(recordings::schedule(c, &manual(two, now + 5 * h, now + 18 * h), &s, now).is_err(), "too long");

        // From the guide: the programme's times and title, padded by the settings.
        let p = ProgramIn {
            epg_channel: "news.one".into(),
            start_ms: now + 10 * h,
            end_ms: now + 11 * h,
            title: "Late News".into(),
            description: None,
            category: None,
            episode_num: None,
            icon: None,
        };
        epg::store_programs(c, Some(&e.playlist), &[p], None)?;
        let pid: i64 = c.query_row("SELECT id FROM epg_programs", [], |r| r.get(0))?;
        let req = RecordingRequest { program_id: Some(pid), title: None, start_ms: None, end_ms: None, ..manual(one, 0, 0) };
        let g = recordings::schedule(c, &req, &s, now)?;
        assert_eq!((g.title.as_str(), g.start_ms, g.pad_before_s, g.pad_after_s), ("Late News", now + 10 * h, 120, 300));
        assert_eq!(recordings::planned_for(c, &[one], now + 9 * h, now + 12 * h)?.len(), 1);
        // Record now with nothing in the guide: the next `record_minutes`.
        let quick = recordings::record_now(c, two, &MediaSettings { record_minutes: 30, ..s.clone() }, now + 6 * h)?;
        assert_eq!(quick.end_ms - quick.start_ms, 30 * 60_000);
        Ok(())
    })
    .unwrap();
}

#[test]
fn missed_and_interrupted_recordings_are_resolved_at_startup() {
    let db = Database::open_in_memory().unwrap();
    let now = 10_000_000;
    db.with_conn(|c| {
        c.execute_batch(&format!(
            "INSERT INTO recordings (id, channel_name, title, start_ms, end_ms, state, bytes) VALUES
               (1, 'A', 'Still on',   {s1}, {e1}, 'recording', 500),
               (2, 'A', 'Was on',     {s2}, {e2}, 'recording', 500),
               (3, 'A', 'Got nothing',{s2}, {e2}, 'recording', 0),
               (4, 'A', 'Missed',     {s2}, {e2}, 'scheduled', 0),
               (5, 'A', 'Upcoming',   {s3}, {e3}, 'scheduled', 0);",
            s1 = now - 1000, e1 = now + 60_000, s2 = now - 90_000, e2 = now - 30_000, s3 = now + 1000, e3 = now + 9000,
        ))?;
        assert_eq!(recordings::recover(c, now)?, 3);
        assert_eq!(recordings::get(c, 1)?.state, RecordingState::Scheduled, "continues while its window lasts");
        assert_eq!(recordings::get(c, 2)?.state, RecordingState::Partial);
        assert_eq!(recordings::get(c, 3)?.state, RecordingState::Failed);
        assert_eq!(recordings::mark_missed(c, now)?, 1);
        assert!(recordings::get(c, 4)?.error.unwrap().starts_with("Missed"));
        assert_eq!(recordings::due(c, now)?, vec![1]);
        assert_eq!(recordings::due(c, now + 2000)?, vec![1, 5]);
        Ok(())
    })
    .unwrap();
}

async fn record(e: &Env, channel: &str, ms: i64) -> recordings::RecordingView {
    let now = now_ms();
    let r = e.media.recording_schedule(manual(channel_id(e, channel), now - 500, now + ms)).await.unwrap();
    Arc::clone(&e.media).tick_recordings(now_ms()).await.unwrap();
    wait_for(5, || e.media.running_recordings().contains(&r.id)).await;
    wait_for(20, || !e.media.running_recordings().contains(&r.id)).await;
    e.db.with_conn(|c| recordings::get(c, r.id)).unwrap()
}

fn hls(r: &Request) -> Reply {
    match r.path.as_str() {
        "/hls/index.m3u8" => Reply::text(
            200,
            "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:10\n#EXTINF:1,\ns10.ts\n#EXTINF:1,\ns11.ts\n#EXTINF:1,\ns12.ts\n",
        )
        .header("Content-Type", "application/vnd.apple.mpegurl"),
        "/hls/s10.ts" | "/hls/s11.ts" | "/hls/s12.ts" => Reply::bytes(200, vec![0x47; 1880]).header("Content-Type", "video/mp2t"),
        "/enc/index.m3u8" => Reply::text(200, "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:1,\na.ts\n")
            .header("Content-Type", "application/vnd.apple.mpegurl"),
        "/live/1.ts" => Reply::bytes(200, vec![0x47; 47_000]).header("Content-Type", "video/mp2t"),
        _ => Reply::status(404),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recordings_capture_reconnect_and_finish() {
    let e = env(true, hls).await;
    // MPEG-TS that ends early: reconnected (and counted) until the window closes.
    let ts = record(&e, "News One", 2500).await;
    assert_eq!(ts.state, RecordingState::Completed, "{ts:?}");
    assert!(ts.reconnects >= 1, "{ts:?}");
    assert!(ts.error.as_deref().unwrap_or("").contains("dropped"), "the note says parts may be missing");
    let path = ts.path.clone().unwrap();
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size >= 47_000 && size % 47_000 == 0 && ts.bytes as u64 == size, "{size} vs {}", ts.bytes);
    assert!(Path::new(&path).starts_with(e.root.join("Recordings")) && path.ends_with(".ts"));
    assert!(e.server.hits("/live/1.ts") >= 2);

    // Live HLS: starts at the newest segment and follows the playlist.
    let h = record(&e, "Sport HLS", 1500).await;
    assert_eq!(h.state, RecordingState::Completed, "{h:?}");
    assert_eq!((e.server.hits("/hls/s10.ts"), e.server.hits("/hls/s12.ts")), (0, 1), "nothing from before the recording, no segment twice");
    assert_eq!(h.bytes, 1880);

    // Encrypted HLS is refused, not retried.
    let enc = record(&e, "Locked", 3000).await;
    assert_eq!(enc.state, RecordingState::Failed);
    assert!(enc.error.unwrap().contains("encrypted"));
    assert_eq!(e.server.hits("/enc/a.ts"), 0);
    assert!(e.media.broker.usage().is_empty(), "recordings release their connections");

    // Removing a recording can delete its file.
    e.media.recording_remove(ts.id, true).await.unwrap();
    assert!(!Path::new(&path).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_a_recording_early_keeps_what_was_recorded() {
    let e = env(true, hls).await;
    let now = now_ms();
    let r = e.media.recording_schedule(manual(channel_id(&e, "News One"), now - 500, now + 60_000)).await.unwrap();
    Arc::clone(&e.media).tick_recordings(now_ms()).await.unwrap();
    wait_for(5, || e.db.with_conn(|c| recordings::get(c, r.id)).unwrap().bytes > 0).await;
    e.media.recording_stop(r.id).await.unwrap();
    wait_for(5, || !e.media.running_recordings().contains(&r.id)).await;
    let done = e.db.with_conn(|c| recordings::get(c, r.id)).unwrap();
    assert_eq!(done.state, RecordingState::Partial, "{done:?}");
    assert!(done.file_exists);
    // A scheduled one is simply cancelled.
    let later = e.media.recording_schedule(manual(channel_id(&e, "Sport HLS"), now + 3_600_000, now + 7_200_000)).await.unwrap();
    e.media.recording_stop(later.id).await.unwrap();
    assert_eq!(e.db.with_conn(|c| recordings::get(c, later.id)).unwrap().state, RecordingState::Cancelled);
}

/* --------------------------------------------------------------- network */

#[tokio::test]
async fn saving_never_forwards_secret_headers_to_another_origin() {
    let other = TestServer::start(|_| Reply::bytes(200, b"ok".to_vec())).await;
    let target = other.url("/file");
    let home = TestServer::start(move |r| match r.path.as_str() {
        "/same" => Reply::redirect(302, "/final"),
        "/final" => Reply::bytes(200, b"ok".to_vec()),
        "/away" => Reply::redirect(302, &target),
        _ => Reply::status(404),
    })
    .await;
    let req = |path: &str| StreamRequest {
        url: home.url(path),
        user_agent: "UA".into(),
        referrer: None,
        headers: vec![("X-Token".into(), "s3cret".into()), ("Authorization".into(), "Bearer t".into()), ("X-Plain".into(), "1".into())],
        secret_headers: vec!["X-Token".into()],
        live: false,
        alternates: vec![],
        scrub: vec![],
        title: "t".into(),
    };
    let client = fetch::client().unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let r = req("/same");
    fetch::open(&client, &r, &r.url, None, &cancel).await.unwrap();
    let fin = home.request("/final").unwrap();
    assert_eq!(fin.header("x-token").as_deref(), Some("s3cret"), "same origin keeps the secret");
    let r = req("/away");
    let o = fetch::open(&client, &r, &r.url, Some(10), &cancel).await.unwrap();
    assert_eq!(o.url.as_str(), other.url("/file"));
    let away = other.request("/file").unwrap();
    assert!(away.header("x-token").is_none() && away.header("authorization").is_none(), "secrets stay home");
    assert_eq!(away.header("x-plain").as_deref(), Some("1"));
    assert_eq!(away.header("range").as_deref(), Some("bytes=10-"));
    assert_eq!(away.header("user-agent").as_deref(), Some("UA"));
}

#[test]
fn position_updates_keep_only_the_newest() {
    let n = crate::playback::Newest::default();
    assert!(n.turn(Some(10)).is_some());
    assert!(n.turn(Some(12)).is_some());
    // An older update arriving late is dropped, as is a repeat.
    assert!(n.turn(Some(11)).is_none());
    assert!(n.turn(Some(12)).is_none());
    assert!(n.turn(Some(13)).is_some());
    // Unnumbered updates always apply.
    assert!(n.turn(None).is_some());
}

#[test]
fn a_newer_position_waits_for_the_move_before_it() {
    let n = Arc::new(crate::playback::Newest::default());
    let moved = Arc::new(std::sync::Mutex::new(Vec::new()));
    let older = n.turn(Some(1)).expect("the first has its turn");
    let newer = std::thread::spawn({
        let (n, moved) = (n.clone(), moved.clone());
        move || {
            let _turn = n.turn(Some(2)).expect("newer");
            moved.lock().unwrap().push(2);
        }
    });
    // Time enough for the newer one to overtake, if it could.
    std::thread::sleep(std::time::Duration::from_millis(50));
    moved.lock().unwrap().push(1);
    drop(older);
    newer.join().unwrap();
    assert_eq!(*moved.lock().unwrap(), [1, 2], "the newest is applied last");
}

/// Catch-up is offered and played only inside the channel's archive window:
/// started programmes no older than `catchup_days`, on a version that says how
/// to address the past, and only while the provider still has them.
#[tokio::test]
async fn catch_up_is_limited_to_the_channels_archive_window() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let gone = Arc::new(AtomicBool::new(false));
    let flag = gone.clone();
    let e = env(true, move |r| {
        if r.path == "/live/1.ts" && r.query.contains("utc=") && !flag.load(Ordering::SeqCst) {
            Reply::bytes(200, vec![0x47; 188 * 8]).header("Content-Type", "video/mp2t")
        } else {
            Reply::status(404)
        }
    })
    .await;
    let news = channel_id(&e, "News One");
    let (now, h, day) = (now_ms(), 3_600_000, 86_400_000);
    let set_days = |days: i64| {
        e.db.with_conn(|c| {
            Ok(c.execute(
                "UPDATE channel_variants SET catchup_days = ?1, raw = '{\"attrs\":[[\"catchup\",\"shift\"]]}' WHERE channel_id = ?2",
                rusqlite::params![days, news],
            )?)
        })
        .unwrap()
    };
    set_days(2);
    let program = |title: &str, start: i64, end: i64| ProgramIn {
        epg_channel: "news.one".into(),
        start_ms: start,
        end_ms: end,
        title: title.into(),
        description: None,
        category: None,
        episode_num: None,
        icon: None,
    };
    let programs = [
        program("Yesterday", now - day, now - day + h),
        program("Last week", now - 7 * day, now - 7 * day + h),
        program("Tonight", now + 2 * h, now + 3 * h),
    ];
    e.db.with_conn(|c| epg::store_programs(c, Some(&e.playlist), &programs, None)).unwrap();
    let id_of = |t: &str| -> i64 { e.db.with_conn(|c| Ok(c.query_row("SELECT id FROM epg_programs WHERE title = ?1", [t], |r| r.get(0))?)).unwrap() };
    let offered = |t: &str| -> bool {
        let (now, id) = (now_ms(), id_of(t));
        e.db.with_conn(|c| crate::catalog::guide::program_detail(c, news, id, now)).unwrap().unwrap().program.catchup
    };
    let cancel = tokio_util::sync::CancellationToken::new();
    let replay = |t: &'static str| {
        let (media, cancel, id) = (e.media.clone(), cancel.clone(), id_of(t));
        async move { media.catchup_request(news, id, &cancel).await }
    };

    // The guide offers it only for started programmes inside the window.
    assert!(offered("Yesterday"));
    assert!(!offered("Last week"), "older than the channel's 2 days");
    assert!(!offered("Tonight"), "not started");

    // The backend enforces the same limits, whatever the interface sends.
    let (req, _) = replay("Yesterday").await.expect("inside the window");
    let start_s = (now - day) / 1000;
    assert!(req.url.contains(&format!("utc={start_s}")) && !req.live, "{}", req.url);
    assert_eq!(req.title, "Yesterday · replay");
    let err = replay("Last week").await.unwrap_err().to_string();
    assert!(err.contains("not available"), "{err}");
    let err = replay("Tonight").await.unwrap_err().to_string();
    assert!(err.contains("not started"), "{err}");

    // Gone from the provider's archive: refused after the availability check.
    gone.store(true, Ordering::SeqCst);
    let err = replay("Yesterday").await.unwrap_err().to_string();
    assert!(err.contains("no longer available"), "{err}");
    gone.store(false, Ordering::SeqCst);

    // A channel without catch-up offers nothing.
    set_days(0);
    assert!(!offered("Yesterday"));
    assert!(replay("Yesterday").await.unwrap_err().to_string().contains("not available"));
}

/// A multi-view tile takes its connection before anything reaches the
/// provider: a full source is refused without a single request to it, even
/// when resolving would otherwise read the stream (secret headers are checked
/// for redirects). A download gives way; a recording or another tile does not.
#[tokio::test]
async fn multi_view_refuses_a_full_source_before_contacting_it() {
    let e = env_with(true, Some(json!({"headers": [["X-Token", "t0k"]]})), |r| match r.path.as_str() {
        "/live/1.ts" => Reply::bytes(200, vec![0x47; 188 * 8]).header("Content-Type", "video/mp2t"),
        "/hls/index.m3u8" => Reply::text(200, "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nseg1.ts\n"),
        _ => Reply::status(404),
    })
    .await;
    e.db.with_conn(|c| set_source_saving(c, &e.provider, true, Some(1))).unwrap();
    let (news, sport) = (channel_id(&e, "News One"), channel_id(&e, "Sport HLS"));
    let cancel = tokio_util::sync::CancellationToken::new();
    let tile = |id: i64| {
        let (media, cancel) = (e.media.clone(), cancel.clone());
        async move { media.tile_source(id, &cancel).await }
    };

    // Full because of a recording: refused, and the provider saw nothing.
    let recording = e.media.broker.acquire(&e.provider, Use::Recording, Some(1), None).unwrap();
    let err = tile(news).await.err().expect("refused").to_string();
    assert!(err.contains("1 recording"), "{err}");
    assert!(e.server.request("/live/1.ts").is_none(), "no connection to a full source");
    drop(recording);

    // Free: the tile gets the connection (the secret-header check reads the stream once).
    let (resolved, lease) = tile(news).await.expect("a free connection");
    assert!(resolved.req.url.ends_with("/live/1.ts"));
    assert_eq!(e.server.request("/live/1.ts").and_then(|r| r.header("x-token")).as_deref(), Some("t0k"));

    // A second tile on the same one-connection source: refused before any request.
    let err = tile(sport).await.err().expect("refused").to_string();
    assert!(err.contains("1 multi-view"), "{err}");
    assert!(e.server.request("/hls/index.m3u8").is_none());
    drop(lease);

    // A download gives its connection to a tile.
    let token = tokio_util::sync::CancellationToken::new();
    let download = e.media.broker.acquire(&e.provider, Use::Download, Some(1), Some(token.clone())).unwrap();
    let (_, lease) = tile(sport).await.expect("the download makes room");
    assert!(token.is_cancelled() && download.was_preempted());
    assert!(e.server.request("/hls/index.m3u8").is_some());
    let usage = e.media.broker.usage();
    assert_eq!(usage.iter().filter(|u| u.provider_id == e.provider).count(), 1, "{usage:?}");
    drop(lease);
}

/// The main player takes its connection before the source is contacted
/// (switching gives the old one back first), and a replaced request never
/// keeps or drops the newer request's connection.
#[tokio::test]
async fn main_player_takes_its_connection_before_contacting_the_source() {
    use crate::catalog::query::PlayableRef;
    let e = env_with(true, Some(json!({"headers": [["X-Token", "t0k"]]})), |r| match r.path.as_str() {
        "/live/1.ts" => Reply::bytes(200, vec![0x47; 188 * 8]).header("Content-Type", "video/mp2t"),
        _ => Reply::status(404),
    })
    .await;
    e.db.with_conn(|c| set_source_saving(c, &e.provider, true, Some(1))).unwrap();
    let news = channel_id(&e, "News One");
    let variant: i64 = e.db.with_conn(|c| Ok(c.query_row("SELECT id FROM channel_variants WHERE channel_id = ?1", [news], |r| r.get(0))?)).unwrap();
    let item = PlayableRef::Channel(crate::ids::ChannelVariantId(variant));
    let held = || e.media.broker.usage().iter().filter(|u| u.provider_id == e.provider).map(|u| (u.kind, u.count)).collect::<Vec<_>>();
    let token = tokio_util::sync::CancellationToken::new;

    // Switching on a one-connection source: the old connection is given back first.
    let first = token();
    e.media.claim_playback_for(item, &first).await.unwrap();
    first.cancel(); // what a new request does to the one it replaces
    let second = token();
    e.media.claim_playback_for(item, &second).await.unwrap();
    assert_eq!(held(), vec![(Use::Playback, 1)]);
    // The replaced request can neither take the connection nor give the newer one back.
    assert!(matches!(e.media.claim_playback_for(item, &first).await, Err(AppError::Cancelled)));
    e.media.release_failed_playback(&first);
    assert_eq!(held(), vec![(Use::Playback, 1)]);
    // The current request failing does give it back.
    e.media.release_failed_playback(&second);
    assert!(held().is_empty());

    // A recording holds the only connection: catch-up is refused before any request.
    let now = now_ms();
    e.db.with_conn(|c| {
        c.execute("UPDATE channel_variants SET catchup_days = 2, raw = '{\"attrs\":[[\"catchup\",\"shift\"]]}' WHERE id = ?1", [variant])?;
        let p = ProgramIn {
            epg_channel: "news.one".into(),
            start_ms: now - 7_200_000,
            end_ms: now - 3_600_000,
            title: "Earlier".into(),
            description: None,
            category: None,
            episode_num: None,
            icon: None,
        };
        epg::store_programs(c, Some(&e.playlist), &[p], None)
    })
    .unwrap();
    let program: i64 = e.db.with_conn(|c| Ok(c.query_row("SELECT id FROM epg_programs WHERE title = 'Earlier'", [], |r| r.get(0))?)).unwrap();
    let recording = e.media.broker.acquire(&e.provider, Use::Recording, Some(1), None).unwrap();
    let err = e.media.catchup_request(news, program, &token()).await.expect_err("refused").to_string();
    assert!(err.contains("1 recording"), "{err}");
    assert!(e.server.request("/live/1.ts").is_none(), "the full source was not contacted");
    drop(recording);

    // Free: the replay holds the main player's connection when it contacts the source.
    let (req, _) = e.media.catchup_request(news, program, &token()).await.unwrap();
    assert!(req.url.contains("utc="));
    assert_eq!(held(), vec![(Use::Playback, 1)]);
    assert!(e.server.request("/live/1.ts").is_some());
    e.media.release_playback();
}

/* ------------------------------------------------- resilience (audit fixes) */

/// A playlist that moves on one segment per request; `odd` answers for some.
fn moving_hls(odd: impl Fn(&str, u32) -> Option<Reply> + Send + Sync + 'static) -> impl Fn(&Request) -> Reply + Send + Sync + 'static {
    let n = std::sync::atomic::AtomicU32::new(0);
    move |r| {
        let k = n.load(std::sync::atomic::Ordering::SeqCst);
        if let Some(reply) = odd(&r.path, k) {
            n.fetch_add(u32::from(r.path.ends_with("m3u8")), std::sync::atomic::Ordering::SeqCst);
            return reply;
        }
        if r.path == "/hls/index.m3u8" {
            n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return Reply::text(200, &format!("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:{k}\n#EXTINF:1,\nseg{k}.ts\n"))
                .header("Content-Type", "application/vnd.apple.mpegurl");
        }
        Reply::bytes(200, vec![0x47; 1880]).header("Content-Type", "video/mp2t")
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_segment_does_not_end_a_recording() {
    let e = env(true, moving_hls(|path, _| (path == "/hls/seg2.ts").then(|| Reply::status(404)))).await;
    let r = record(&e, "Sport HLS", 6_000).await;
    assert_eq!(r.state, RecordingState::Completed, "{r:?}");
    assert!(r.bytes >= 3 * 1880, "recorded on past the gap: {r:?}");
    assert!(r.error.unwrap().contains("may be missing"), "and says there is one");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_passing_refusal_does_not_end_a_recording() {
    // The link expires for a moment while recording.
    let e = env(true, moving_hls(|path, k| (path.ends_with("m3u8") && k == 2).then(|| Reply::status(403)))).await;
    let r = record(&e, "Sport HLS", 8_000).await;
    assert_eq!(r.state, RecordingState::Completed, "{r:?}");
    assert!(r.bytes > 2 * 1880 && r.reconnects >= 1, "{r:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_credentials_still_end_a_recording_at_once() {
    let e = env(true, |_| Reply::status(401)).await;
    let r = record(&e, "News One", 15_000).await;
    assert_eq!(r.state, RecordingState::Failed, "{r:?}");
    assert_eq!(e.server.hits("/live/1.ts"), 1, "never asked twice");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_waiting_for_a_connection_stays_quiet() {
    let body = content(50_000);
    let e = env(true, move |r| ranged(&body, r)).await;
    e.db.with_conn(|c| set_source_saving(c, &e.provider, true, Some(1))).unwrap();
    e.media.set_watching(Arc::new(|| true));
    e.media.claim_playback(e.playlist.as_str(), &tokio_util::sync::CancellationToken::new()).await.unwrap();
    let writes = || e.db.with_conn(|c| Ok(c.query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))?)).unwrap();
    let before = writes();
    let scheduler = tokio::spawn(Arc::clone(&e.media).run());
    let d = e.media.download_add(movie_ref(&e, "Heat"), None).await.unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let n = writes() - before;
    assert!(n < 20, "{n} writes while only waiting");
    let waiting = e.db.with_conn(|c| downloads::get(c, d.id)).unwrap();
    assert_eq!(waiting.state, DownloadState::Queued);
    assert!(waiting.waiting.unwrap().contains("allows 1 connection"), "still says why");
    // The connection is free again: it starts on its own.
    e.media.set_watching(Arc::new(|| false));
    wait_for(10, || e.db.with_conn(|c| downloads::get(c, d.id)).unwrap().state == DownloadState::Completed).await;
    e.media.shutdown();
    scheduler.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refreshing_the_guide_keeps_what_catch_up_replays() {
    let e = env(true, hls).await;
    let now = now_ms();
    let hour = 3_600_000;
    let p = |title: &str, start: i64| ProgramIn {
        epg_channel: "news.one".into(),
        start_ms: start,
        end_ms: start + hour,
        title: title.into(),
        description: None,
        category: None,
        episode_num: None,
        icon: None,
    };
    let owner = epg::GuideOwner::Playlist(e.playlist.clone());
    let titles = || -> Vec<String> {
        e.db.with_conn(|c| {
            let mut s = c.prepare("SELECT title FROM epg_programs ORDER BY start_ms")?;
            let rows = s.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .unwrap()
    };
    e.db.with_conn(|c| epg::write_guide_batch(c, &owner, 1, &[p("Days ago", now - 72 * hour), p("Earlier", now - 3 * hour), p("Dropped", now + 2 * hour)])).unwrap();
    // The next guide starts four hours ago, with other times for what it lists.
    e.db.with_conn(|c| {
        epg::write_guide_batch(c, &owner, 2, &[p("Before", now - 4 * hour), p("Earlier, moved", now - 2 * hour), p("Next", now + hour)])?;
        epg::finish_guide(c, &owner, 2, now).map(|_| ())
    })
    .unwrap();
    assert_eq!(titles(), ["Days ago", "Before", "Earlier, moved", "Next"], "past kept, corrections and cancellations applied");
    // A guide that only looks ahead takes nothing away from the past.
    e.db.with_conn(|c| {
        epg::write_guide_batch(c, &owner, 3, &[p("Later", now + 5 * hour)])?;
        epg::finish_guide(c, &owner, 3, now).map(|_| ())
    })
    .unwrap();
    assert_eq!(titles(), ["Days ago", "Before", "Earlier, moved", "Later"]);
}

#[tokio::test]
async fn closing_warns_about_recordings() {
    let e = env(true, hls).await;
    let (now, hour) = (now_ms(), 3_600_000);
    let warn = || e.db.with_conn(|c| recordings::close_warning(c, now, now + 12 * hour)).unwrap();
    assert_eq!(warn(), None);
    e.media.recording_schedule(manual(channel_id(&e, "News One"), now + 48 * hour, now + 49 * hour)).await.unwrap();
    assert_eq!(warn(), None, "days away");
    e.media.recording_schedule(manual(channel_id(&e, "News One"), now + hour, now + 2 * hour)).await.unwrap();
    let w = warn().unwrap();
    assert_eq!((w.recording.len(), w.upcoming, w.next_start_ms), (0, 1, Some(now + hour)));
    e.db.with_conn(|c| Ok(c.execute("UPDATE recordings SET state = 'recording' WHERE start_ms = ?1", [now + hour])?)).unwrap();
    let w = warn().unwrap();
    assert_eq!((w.recording.len(), w.upcoming), (1, 0));
}
