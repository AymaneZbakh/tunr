//! Stage 04 target-dataset benchmark: the combined library and guide import.
//!
//! ```text
//! cargo run --release --example bench_target              (default: 10 000 guide channels × 7 days)
//! cargo run --release --example bench_target -- 20000 7   (guide channels, days)
//! ```
//!
//! Source A: 20 000 live channels, 50 000 movies, 20 000 series with 200 000
//! episodes (one M3U, served over HTTP from a child process). Source B: a
//! second provider overlapping part of A (other qualities / languages), so the
//! combined library and conservative grouping are exercised. Guide: a gzipped
//! multi-day XMLTV feed. Prints one JSON object per phase. Peak memory is the
//! process-wide peak working set *so far* (it only grows). Nothing here is used
//! by the app.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::json;
use tokio_util::sync::CancellationToken;
use tunr_lib::catalog::library::{self, ItemKind, ItemRef, LibraryQuery};
use tunr_lib::catalog::{epg, query, ContentKind, SortOrder};
use tunr_lib::connections::{self, MemoryVault, ProviderInput, ProviderKind};
use tunr_lib::db::Database;
use tunr_lib::ids::PlaylistId;
use tunr_lib::net::{self, RequestProfile};
use tunr_lib::sources::guide::{self, GuideRequest};
use tunr_lib::sources::import::{self, ImportOptions, ImportReport, ImportRequest};
use tunr_lib::sources::{Origin, SourceSpec};
use tunr_lib::testkit::{Reply, TestServer};

#[cfg(windows)]
mod proc {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    /// (peak working set, current working set) in bytes.
    pub fn memory() -> (u64, u64) {
        // SAFETY: plain out-parameter call on the current process.
        unsafe {
            let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb);
            (c.PeakWorkingSetSize as u64, c.WorkingSetSize as u64)
        }
    }

    pub fn cpu_secs() -> f64 {
        let ft = |f: FILETIME| ((u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)) as f64 / 1e7;
        // SAFETY: plain out-parameter call on the current process.
        unsafe {
            let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut a, mut b, mut k, mut u) = (z, z, z, z);
            GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u);
            ft(k) + ft(u)
        }
    }
}

const MB: f64 = 1024.0 * 1024.0;
const LIVE: usize = 20_000;
const MOVIES: usize = 50_000;
const SERIES: usize = 20_000;
const EPISODES_PER_SERIES: usize = 10;
const COUNTRIES: [&str; 8] = ["FR", "UK", "DE", "ES", "IT", "PL", "NL", "TR"];
const WORDS: [&str; 10] = ["Sport", "News", "Cinema", "Kids", "Music", "Docs", "World", "Prime", "Drama", "Action"];

fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn mem() -> serde_json::Value {
    let (peak, now) = proc::memory();
    json!({ "peakWorkingSetMB": (peak as f64 / MB).round(), "workingSetMB": (now as f64 / MB).round() })
}

/// Live channel `i`: country-tagged, every 10th with a second quality of the previous.
fn channel_line(i: usize) -> (String, String) {
    let base = if i % 10 == 9 { i - 1 } else { i };
    let (cc, word) = (COUNTRIES[base % COUNTRIES.len()], WORDS[base % WORDS.len()]);
    let quality = if i % 10 == 9 { "FHD" } else { "HD" };
    (format!("{cc}: {word} {base} {quality}"), format!("{}{base}.tv", word.to_lowercase()))
}

/// Source A: the Stage 04 target dataset.
fn write_source_a(path: &Path) -> u64 {
    let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(path).unwrap());
    writeln!(w, "#EXTM3U").unwrap();
    for i in 0..LIVE {
        let (name, tvg) = channel_line(i);
        let cc = COUNTRIES[i % COUNTRIES.len()];
        writeln!(w, "#EXTINF:-1 tvg-id=\"{tvg}\" tvg-logo=\"http://img.example/l/{i}.png\" group-title=\"{cc} | {}\",{name}", WORDS[i % 10]).unwrap();
        writeln!(w, "http://cdn.example/live/u/p/{i}.ts").unwrap();
    }
    for i in 0..MOVIES {
        // 5% are a second (MULTI) version of the previous title.
        let (t, marker) = if i % 20 == 19 { (i - 1, " MULTI") } else { (i, "") };
        writeln!(w, "#EXTINF:-1 tvg-logo=\"http://img.example/p/{i}.jpg\" group-title=\"VOD | {}\",{} Film {t} ({}){marker}", WORDS[t % 10], WORDS[t % 10], 1960 + t % 64).unwrap();
        writeln!(w, "http://cdn.example/movie/u/p/{i}.mkv").unwrap();
    }
    for s in 0..SERIES {
        for e in 0..EPISODES_PER_SERIES {
            writeln!(w, "#EXTINF:-1 group-title=\"Series | {}\",{} Show {s} S{:02}E{:02}", WORDS[s % 10], WORDS[s % 10], 1 + e / 5, 1 + e % 5).unwrap();
            writeln!(w, "http://cdn.example/series/u/p/{s}_{e}.mp4").unwrap();
        }
    }
    w.flush().unwrap();
    std::fs::metadata(path).unwrap().len()
}

/// Source B: 5 000 channels A also has (4K), 2 000 new; 10 000 shared films, 5 000 new.
fn write_source_b(path: &Path) -> u64 {
    let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(path).unwrap());
    writeln!(w, "#EXTM3U").unwrap();
    for i in 0..7_000 {
        let base = if i < 5_000 { i * 4 } else { 100_000 + i };
        let (cc, word) = (COUNTRIES[base % COUNTRIES.len()], WORDS[base % WORDS.len()]);
        writeln!(w, "#EXTINF:-1 tvg-id=\"{}{base}.tv\" group-title=\"{cc} | {word}\",{cc}: {word} {base} 4K", word.to_lowercase()).unwrap();
        writeln!(w, "http://b.example/live/{i}.ts").unwrap();
    }
    for i in 0..15_000 {
        let t = if i < 10_000 { i * 5 } else { 200_000 + i };
        writeln!(w, "#EXTINF:-1 group-title=\"Films | {}\",FR: {} Film {t} ({})", WORDS[t % 10], WORDS[t % 10], 1960 + t % 64).unwrap();
        writeln!(w, "http://b.example/movie/{i}.mkv").unwrap();
    }
    w.flush().unwrap();
    std::fs::metadata(path).unwrap().len()
}

fn xmltv_time(ms: i64) -> String {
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

/// Gzipped XMLTV: `channels` guide channels known to A (plus 10% unknown ones),
/// hourly programmes over `days` starting 12 h ago. Returns (gz bytes, xml bytes, programmes).
fn write_guide(path: &Path, channels: usize, days: usize, now: i64) -> (u64, u64, u64) {
    let file = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(path).unwrap());
    let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut xml_bytes = 0u64;
    let mut out = |s: &str, gz: &mut flate2::write::GzEncoder<_>| {
        xml_bytes += s.len() as u64;
        gz.write_all(s.as_bytes()).unwrap();
    };
    out("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<tv generator-info-name=\"bench\">\n", &mut gz);
    let ids: Vec<String> = (0..channels)
        .map(|k| {
            let i = (k * 2) % LIVE; // spread over A's lineup (skips the FHD duplicates' odd slots)
            channel_line(if i % 10 == 9 { i - 1 } else { i }).1
        })
        .chain((0..channels / 10).map(|k| format!("unknown{k}.tv")))
        .collect();
    for id in &ids {
        out(&format!("<channel id=\"{id}\"><display-name>{id}</display-name></channel>\n"), &mut gz);
    }
    let start = (now - 12 * 3_600_000) / 3_600_000 * 3_600_000;
    let mut programmes = 0u64;
    let mut line = String::with_capacity(512);
    for id in &ids {
        for h in 0..days * 24 {
            let s = start + h as i64 * 3_600_000;
            line.clear();
            use std::fmt::Write as _;
            writeln!(
                line,
                "<programme start=\"{}\" stop=\"{}\" channel=\"{id}\"><title lang=\"en\">Programme {h} on {id}</title><desc lang=\"en\">An episode of a long-running series &amp; more: hour {h} of the schedule.</desc><category lang=\"en\">{}</category></programme>",
                xmltv_time(s),
                xmltv_time(s + 3_600_000),
                WORDS[h % 10]
            )
            .unwrap();
            out(&line, &mut gz);
            programmes += 1;
        }
    }
    out("</tv>\n", &mut gz);
    gz.finish().unwrap().flush().unwrap();
    (std::fs::metadata(path).unwrap().len(), xml_bytes, programmes)
}

/// Serves a file from a child process so its memory is not counted here.
struct ChildServer {
    child: std::process::Child,
    url: String,
}

impl ChildServer {
    fn start(body_path: &Path) -> Self {
        use std::io::BufRead;
        let exe = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(exe)
            .args(["serve", &body_path.display().to_string()])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        Self { child, url: line.trim().to_owned() }
    }
}

impl Drop for ChildServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn add_source(db: &Database, name: &str, url: &str) -> PlaylistId {
    let vault = MemoryVault::default();
    let input = ProviderInput { kind: ProviderKind::M3u, name: name.into(), config: json!({ "url": url }), secret: None };
    db.with_conn(|c| connections::create(c, &vault, &input)).unwrap().playlists[0].id.clone()
}

fn spec(url: &str) -> SourceSpec {
    SourceSpec::M3u { origin: Origin::Url(url.into()), profile: RequestProfile::default(), secret_headers: vec![] }
}

async fn import(db: &Database, playlist: &PlaylistId, spec: &SourceSpec) -> ImportReport {
    let client = net::build_client().unwrap();
    let report = import::run(ImportRequest {
        db,
        client: &client,
        playlist,
        spec,
        cancel: &CancellationToken::new(),
        progress: Arc::new(|_| {}),
        options: ImportOptions::default(),
    })
    .await
    .expect("import");
    assert!(report.warnings.is_empty(), "import produced warnings: {:?}", report.warnings);
    report
}

async fn import_guide(db: &Database, playlist: &PlaylistId, spec: &SourceSpec) -> guide::GuideReport {
    let client = net::build_client().unwrap();
    guide::run(GuideRequest { db, client: &client, playlist, spec, cancel: &CancellationToken::new(), progress: Arc::new(|_| {}) })
        .await
        .expect("guide")
        .expect("a guide")
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

fn time_ms<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let s = Instant::now();
    let v = f();
    (v, s.elapsed().as_secs_f64() * 1000.0)
}

/// Median of `runs` timings of `f`, ms.
fn median_ms(runs: usize, mut f: impl FnMut()) -> f64 {
    let mut v: Vec<f64> = (0..runs).map(|_| time_ms(&mut f).1).collect();
    r2(pct(&mut v, 0.5))
}

/// Library query latency (what the pages run), on the reader pool.
fn library_latency(db: &Database) -> serde_json::Value {
    let q = |l: LibraryQuery| move || {
        std::hint::black_box(db.with_reader(|c| library::channels(c, &l)).unwrap());
    };
    let page = |sort| LibraryQuery { sort: Some(sort), limit: Some(200), ..LibraryQuery::default() };
    let first_page_position = median_ms(7, q(page(SortOrder::Position)));
    let first_page_title = median_ms(7, q(page(SortOrder::Title)));
    let category = median_ms(7, q(LibraryQuery { category: Some("FR | Sport".into()), limit: Some(200), ..LibraryQuery::default() }));
    let favourites = median_ms(7, q(LibraryQuery { favorites_only: true, limit: Some(200), ..LibraryQuery::default() }));

    // Deep paging: walk 50 pages of 200 channels by cursor.
    let mut pages = Vec::new();
    let mut cursor = None;
    for _ in 0..50 {
        let l = LibraryQuery { cursor: cursor.clone(), limit: Some(200), ..LibraryQuery::default() };
        let (p, ms) = time_ms(|| db.with_reader(|c| library::channels(c, &l)).unwrap());
        pages.push(ms);
        match p.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    let movies = |sort| {
        let l = LibraryQuery { sort: Some(sort), limit: Some(200), ..LibraryQuery::default() };
        median_ms(7, || {
            std::hint::black_box(db.with_reader(|c| library::movies(c, &l)).unwrap());
        })
    };
    let series_recent = median_ms(7, || {
        let l = LibraryQuery { sort: Some(SortOrder::Recent), limit: Some(200), ..LibraryQuery::default() };
        std::hint::black_box(db.with_reader(|c| library::series(c, &l)).unwrap());
    });
    let movie_search = median_ms(7, || {
        let l = LibraryQuery { search: Some("drama film 12".into()), limit: Some(200), ..LibraryQuery::default() };
        std::hint::black_box(db.with_reader(|c| library::movies(c, &l)).unwrap());
    });
    let categories: Vec<f64> = [ContentKind::Live, ContentKind::Movie, ContentKind::Series]
        .into_iter()
        .map(|k| median_ms(5, || {
            std::hint::black_box(db.with_reader(|c| library::categories(c, None, k)).unwrap());
        }))
        .collect();
    let totals = median_ms(5, || {
        std::hint::black_box(db.with_reader(|c| library::totals(c, None)).unwrap());
    });
    let terms = ["sport", "news 12", "cinema film", "drama show 5", "kids", "zzzz-no-hit", "act", "world 99"];
    let mut search = Vec::new();
    for _ in 0..5 {
        for t in terms {
            search.push(time_ms(|| std::hint::black_box(db.with_reader(|c| library::search(c, t, 30)).unwrap())).1);
        }
    }
    let ch = db.with_reader(|c| library::channels(c, &LibraryQuery { limit: Some(1), ..LibraryQuery::default() })).unwrap().items[0].channel_id.0;
    let variants = median_ms(9, || {
        std::hint::black_box(db.with_reader(|c| library::variants(c, ItemRef { kind: ItemKind::Channel, id: ch })).unwrap());
    });
    let resolve = median_ms(9, || {
        std::hint::black_box(db.with_reader(|c| library::resolve(c, ItemRef { kind: ItemKind::Channel, id: ch }, None)).unwrap());
    });
    let series_id = db.with_reader(|c| library::series(c, &LibraryQuery { limit: Some(1), ..LibraryQuery::default() })).unwrap().items[0].series_id;
    let series_detail = median_ms(5, || {
        std::hint::black_box(db.with_reader(|c| query::series_detail(c, series_id)).unwrap());
    });
    json!({
        "channelsFirstPageMs": first_page_position,
        "channelsByNameFirstPageMs": first_page_title,
        "channelsCategoryMs": category,
        "channelsFavoritesMs": favourites,
        "channelsNextPageP50Ms": r2(pct(&mut pages.clone(), 0.5)),
        "channelsNextPageMaxMs": r2(pct(&mut pages, 1.0)),
        "moviesByPositionMs": movies(SortOrder::Position),
        "moviesByTitleMs": movies(SortOrder::Title),
        "moviesRecentMs": movies(SortOrder::Recent),
        "moviesSearchMs": movie_search,
        "seriesRecentMs": series_recent,
        "categoriesLiveMovieSeriesMs": categories,
        "totalsMs": totals,
        "searchP50Ms": r2(pct(&mut search.clone(), 0.5)),
        "searchP95Ms": r2(pct(&mut search, 0.95)),
        "variantsMs": variants,
        "resolveMs": resolve,
        "seriesDetailMs": series_detail,
    })
}

/// Reader latency while `work` runs: what the interface would see during an import.
async fn latency_during<F: std::future::Future>(db: &Database, work: F) -> (F::Output, serde_json::Value) {
    let stop = Arc::new(AtomicBool::new(false));
    let samples = Arc::new(Mutex::new(Vec::<f64>::new()));
    let probe = {
        let (db, stop, samples) = (db.clone(), Arc::clone(&stop), Arc::clone(&samples));
        std::thread::spawn(move || {
            let qs = [
                LibraryQuery { limit: Some(200), ..LibraryQuery::default() },
                LibraryQuery { sort: Some(SortOrder::Recent), limit: Some(200), ..LibraryQuery::default() },
                LibraryQuery { search: Some("sport".into()), limit: Some(100), ..LibraryQuery::default() },
            ];
            let mut i = 0usize;
            while !stop.load(Ordering::Relaxed) {
                let l = &qs[i % qs.len()];
                let s = Instant::now();
                let _ = match i % 3 {
                    0 => db.with_reader(|c| library::channels(c, l)).map(|_| ()),
                    1 => db.with_reader(|c| library::movies(c, l)).map(|_| ()),
                    _ => db.with_reader(|c| library::search(c, "news", 30)).map(|_| ()),
                };
                samples.lock().unwrap().push(s.elapsed().as_secs_f64() * 1000.0);
                i += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        })
    };
    let out = work.await;
    stop.store(true, Ordering::Relaxed);
    probe.join().unwrap();
    let mut v = samples.lock().unwrap().clone();
    let n = v.len();
    (out, json!({ "readerQueries": n, "p50Ms": r2(pct(&mut v.clone(), 0.5)), "p95Ms": r2(pct(&mut v.clone(), 0.95)), "maxMs": r2(pct(&mut v, 1.0)) }))
}

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("serve") {
        let body: Arc<Vec<u8>> = Arc::new(std::fs::read(&args[2]).unwrap());
        let server = TestServer::start(move |_| Reply::bytes(200, body.as_ref().clone()).chunked()).await;
        println!("{}", server.base());
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    }
    let guide_channels: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10_000);
    let guide_days: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(7);
    let dir = tempfile::tempdir().unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;

    let t = Instant::now();
    let a_bytes = write_source_a(&dir.path().join("a.m3u"));
    let b_bytes = write_source_b(&dir.path().join("b.m3u"));
    let (gz_bytes, xml_bytes, programmes) = write_guide(&dir.path().join("guide.xml.gz"), guide_channels, guide_days, now);
    println!(
        "{}",
        json!({ "phase": "generate", "sourceAMB": r2(a_bytes as f64 / MB), "sourceBMB": r2(b_bytes as f64 / MB),
                "guideGzMB": r2(gz_bytes as f64 / MB), "guideXmlMB": r2(xml_bytes as f64 / MB), "guideProgrammes": programmes,
                "sec": r2(t.elapsed().as_secs_f64()) })
    );
    let (srv_a, srv_b, srv_g) =
        (ChildServer::start(&dir.path().join("a.m3u")), ChildServer::start(&dir.path().join("b.m3u")), ChildServer::start(&dir.path().join("guide.xml.gz")));
    let db_path = dir.path().join("bench.db");
    let db = Database::open(&db_path).unwrap();
    let (url_a, url_b, url_g) = (format!("{}/a.m3u", srv_a.url), format!("{}/b.m3u", srv_b.url), format!("{}/guide.xml.gz", srv_g.url));
    let a = add_source(&db, "Source A", &url_a);
    let b = add_source(&db, "Source B", &url_b);
    let (spec_a, spec_b) = (spec(&url_a), spec(&url_b));

    // 1. First import of A (progressive), with reader latency during it.
    let cpu0 = proc::cpu_secs();
    let t = Instant::now();
    let (r, during) = latency_during(&db, import(&db, &a, &spec_a)).await;
    let wall = t.elapsed().as_secs_f64();
    let s = &r.summary;
    println!(
        "{}",
        json!({ "phase": "importA", "sec": r2(wall), "cpuSec": r2(proc::cpu_secs() - cpu0), "entries": LIVE + MOVIES + SERIES * EPISODES_PER_SERIES,
                "channels": s.channels, "movies": s.movies, "series": s.series, "episodes": s.episodes,
                "firstCommitMs": r.first_commit_ms, "readerDuringImport": during, "memory": mem() })
    );

    // 2. Second source.
    let t = Instant::now();
    let r = import(&db, &b, &spec_b).await;
    println!("{}", json!({ "phase": "importB", "sec": r2(t.elapsed().as_secs_f64()), "channels": r.summary.channels, "movies": r.summary.movies, "memory": mem() }));
    let totals = db.with_reader(|c| library::totals(c, None)).unwrap();
    let variants: (i64, i64) = db
        .with_reader(|c| Ok(c.query_row("SELECT (SELECT count(*) FROM channel_variants), (SELECT count(*) FROM movie_variants)", [], |r| Ok((r.get(0)?, r.get(1)?)))?))
        .unwrap();
    println!(
        "{}",
        json!({ "phase": "combined", "libraryChannels": totals.channels, "libraryMovies": totals.movies, "librarySeries": totals.series,
                "channelVariants": variants.0, "movieVariants": variants.1 })
    );

    db.with_conn(|c| Ok(c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?)).unwrap();
    let catalog_mb = std::fs::metadata(&db_path).map(|m| m.len() as f64 / MB).unwrap_or(0.0);
    println!("{}", json!({ "phase": "catalogSize", "dbMB": catalog_mb.round() }));

    // 3. Guide for A.
    db.with_conn(|c| Ok(c.execute("UPDATE playlists SET epg_url = ?2 WHERE id = ?1", rusqlite::params![a, url_g])?)).unwrap();
    let cpu0 = proc::cpu_secs();
    let t = Instant::now();
    let (g, during) = latency_during(&db, import_guide(&db, &a, &spec_a)).await;
    println!(
        "{}",
        json!({ "phase": "guide", "sec": r2(t.elapsed().as_secs_f64()), "cpuSec": r2(proc::cpu_secs() - cpu0), "downloadedMB": r2(g.bytes as f64 / MB),
                "programmesRead": g.stats.programmes, "kept": g.stats.kept, "otherChannels": g.stats.other_channels, "outsideWindow": g.stats.outside_window,
                "programmesPerSec": (g.stats.programmes as f64 / t.elapsed().as_secs_f64()).round(),
                "readerDuringGuide": during, "memory": mem() })
    );
    let epg_id = channel_line(0).1;
    let on_now = db.with_reader(|c| epg::programs_between(c, &epg_id, now - 3_600_000, now + 6 * 3_600_000)).unwrap().len();
    let guide_ms = median_ms(9, || {
        std::hint::black_box(db.with_reader(|c| epg::programs_between(c, &epg_id, now - 3_600_000, now + 6 * 3_600_000)).unwrap());
    });

    // 4. Query latency on the combined library.
    println!("{}", json!({ "phase": "queries", "library": library_latency(&db), "guideWindowMs": guide_ms, "guideWindowRows": on_now, "memory": mem() }));

    // 5. Refresh costs (unchanged content), with reader latency during the catalog refresh.
    let t = Instant::now();
    let (_, during) = latency_during(&db, import(&db, &a, &spec_a)).await;
    let refresh_a = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let g2 = import_guide(&db, &a, &spec_a).await;
    let refresh_guide = t.elapsed().as_secs_f64();
    println!(
        "{}",
        json!({ "phase": "refresh", "catalogASec": r2(refresh_a), "readerDuringRefresh": during, "guideSec": r2(refresh_guide),
                "guideRemoved": g2.removed, "memory": mem() })
    );

    // 6. Cached startup: reopen, then what the first screen needs.
    let db_mb = std::fs::metadata(&db_path).map(|m| m.len() as f64 / MB).unwrap_or(0.0);
    drop(db);
    let t = Instant::now();
    let db = Database::open(&db_path).unwrap();
    let open_ms = t.elapsed().as_secs_f64() * 1000.0;
    let first = db.with_reader(|c| library::channels(c, &LibraryQuery { limit: Some(200), ..LibraryQuery::default() })).unwrap();
    let first_ms = t.elapsed().as_secs_f64() * 1000.0;
    let _ = db.with_reader(|c| library::totals(c, None)).unwrap();
    let _ = db.with_reader(|c| library::categories(c, None, ContentKind::Live)).unwrap();
    let _ = db.with_reader(|c| library::movies(c, &LibraryQuery { sort: Some(SortOrder::Recent), limit: Some(24), ..LibraryQuery::default() })).unwrap();
    let home_ms = t.elapsed().as_secs_f64() * 1000.0;
    assert!(!first.items.is_empty());
    println!(
        "{}",
        json!({ "phase": "startup", "dbMB": db_mb.round(), "openMs": r2(open_ms), "firstChannelPageMs": r2(first_ms),
                "firstScreenMs": r2(home_ms), "note": "no network: the catalog is read from SQLite; refresh runs later in the background" })
    );
    println!("{}", json!({ "phase": "end", "memory": mem() }));
    drop((srv_a, srv_b, srv_g));
}
