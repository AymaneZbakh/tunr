//! Import / query benchmark on synthetic data.
//!
//! ```text
//! cargo run --release --example bench_import -- m3u-file 100000
//! cargo run --release --example bench_import -- m3u-http 100000
//! cargo run --release --example bench_import -- xtream 100000
//! cargo run --release --example bench_import -- batch 100000     (batch-size sweep)
//! ```
//!
//! Run one size per process: peak memory is process-wide. Prints one JSON
//! line per measurement. Nothing here is used by the app.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use tokio_util::sync::CancellationToken;
use tunr_lib::catalog::{query, PageQuery};
use tunr_lib::connections::{self, MemoryVault, ProviderInput, ProviderKind};
use tunr_lib::db::Database;
use tunr_lib::ids::PlaylistId;
use tunr_lib::net::{self, RequestProfile};
use tunr_lib::sources::import::{self, ImportOptions, ImportReport, ImportRequest};
use tunr_lib::sources::{Origin, SourceSpec, XtreamAccount};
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

    /// User + kernel CPU time of the process, seconds.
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

/// Synthetic panel-style playlist: 70% live, 25% movies, 5% episodes.
fn write_playlist(path: &Path, n: usize) -> u64 {
    use std::io::Write;
    let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(path).unwrap());
    writeln!(w, "#EXTM3U url-tvg=\"http://epg.example/xmltv.php\"").unwrap();
    let words = ["Sport", "News", "Cinema", "Kids", "Music", "Docs", "World", "Prime", "Drama", "Action"];
    for i in 0..n {
        let r = i % 20;
        let word = words[i % words.len()];
        if r < 14 {
            writeln!(w, "#EXTINF:-1 tvg-id=\"{word}{i}.tv\" tvg-name=\"{word} {i} HD\" tvg-logo=\"http://img.example/logo/{i}.png\" group-title=\"{word} | Country {}\",{word} {i} HD", i % 40).unwrap();
            writeln!(w, "http://cdn.example:8080/live/user/secret/{i}.ts").unwrap();
        } else if r < 19 {
            writeln!(w, "#EXTINF:-1 tvg-logo=\"http://img.example/poster/{i}.jpg\" group-title=\"VOD | {word}\",{word} Movie {i} ({})", 1960 + i % 64).unwrap();
            writeln!(w, "http://cdn.example:8080/movie/user/secret/{i}.mkv").unwrap();
        } else {
            writeln!(w, "#EXTINF:-1 group-title=\"Series | {word}\",{word} Show {} S{:02}E{:02}", i % 997, 1 + (i / 997) % 9, 1 + i % 24).unwrap();
            writeln!(w, "http://cdn.example:8080/series/user/secret/{i}.mp4").unwrap();
        }
    }
    w.flush().unwrap();
    std::fs::metadata(path).unwrap().len()
}

/// Writes a `get_live_streams`-style JSON array straight to disk, so the
/// generator never holds the body in memory (peak working set is lifetime-wide).
fn write_xtream_body(path: &Path, n: usize) -> u64 {
    use std::io::Write;
    let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(path).unwrap());
    w.write_all(b"[").unwrap();
    for i in 0..n {
        if i > 0 {
            w.write_all(b",").unwrap();
        }
        write!(
            w,
            r#"{{"num":{i},"name":"Channel {i} HD","stream_type":"live","stream_id":{i},"stream_icon":"http://img.example/logo/{i}.png","epg_channel_id":"ch{i}.tv","added":"1700000000","category_id":"{}","custom_sid":"","tv_archive":0,"direct_source":"","tv_archive_duration":0}}"#,
            1 + i % 50
        )
        .unwrap();
    }
    w.write_all(b"]").unwrap();
    w.flush().unwrap();
    std::fs::metadata(path).unwrap().len()
}

/// Panel-shaped `get_live_streams` / `get_vod_streams` / `get_series` bodies
/// sized like a real large account; returns total bytes.
fn write_xtream_full(dir: &Path, live: usize, vod: usize, series: usize) -> u64 {
    use std::io::Write;
    let open = |name: &str| std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(dir.join(name)).unwrap());
    let mut w = open("live.json");
    w.write_all(b"[").unwrap();
    for i in 0..live {
        let sep = if i > 0 { "," } else { "" };
        write!(w, r#"{sep}{{"num":{i},"name":"FR| CANAL {i} FHD","stream_type":"live","stream_id":{i},"stream_icon":"http://img.example.net/picons/{i}.png","epg_channel_id":"canal{i}.fr","added":"1700000000","is_adult":0,"category_id":"{}","category_ids":[{}],"custom_sid":"","tv_archive":0,"direct_source":"","tv_archive_duration":0}}"#, 1 + i % 300, 1 + i % 300).unwrap();
    }
    w.write_all(b"]").unwrap();
    w.flush().unwrap();
    let mut w = open("vod.json");
    w.write_all(b"[").unwrap();
    for i in 0..vod {
        let sep = if i > 0 { "," } else { "" };
        write!(w, r#"{sep}{{"num":{i},"name":"EN| The Movie Title Number {i} ({})","title":"The Movie Title Number {i}","year":"{}","stream_type":"movie","stream_id":{i},"stream_icon":"https://image.tmdb.org/t/p/w600_and_h900_bestv2/abcdefghijklmnop{i}.jpg","rating":"7.1","rating_5based":3.6,"added":"1700000000","is_adult":0,"category_id":"{}","category_ids":[{}],"container_extension":"mkv","custom_sid":"","direct_source":""}}"#, 1960 + i % 64, 1960 + i % 64, 400 + i % 200, 400 + i % 200).unwrap();
    }
    w.write_all(b"]").unwrap();
    w.flush().unwrap();
    let mut w = open("series.json");
    w.write_all(b"[").unwrap();
    for i in 0..series {
        let sep = if i > 0 { "," } else { "" };
        write!(w, r#"{sep}{{"num":{i},"name":"EN| A Series Called {i} ({})","title":"A Series Called {i}","year":"{}","stream_type":"series","series_id":{i},"cover":"https://image.tmdb.org/t/p/w600_and_h900_bestv2/qrstuvwxyzabcd{i}.jpg","plot":"After a strange event in a small town, a group of friends discovers a secret that changes everything they believed about their families, their past and the world around them.","cast":"Actor One, Actor Two, Actor Three, Actor Four","director":"Some Director","genre":"Drama / Mystery / Thriller","release_date":"2019-05-01","releaseDate":"2019-05-01","last_modified":"1700000000","rating":"7.8","rating_5based":3.9,"backdrop_path":["https://image.tmdb.org/t/p/w1280/backdrop{i}.jpg"],"youtube_trailer":"abcdEFGhij","episode_run_time":"45","category_id":"{}","category_ids":[{}]}}"#, 1990 + i % 34, 1990 + i % 34, 700 + i % 150, 700 + i % 150).unwrap();
    }
    w.write_all(b"]").unwrap();
    w.flush().unwrap();
    ["live.json", "vod.json", "series.json"].iter().map(|f| std::fs::metadata(dir.join(f)).unwrap().len()).sum()
}

fn fixture(dir: &Path) -> (Database, PlaylistId) {
    let db = Database::open(&dir.join("bench.db")).unwrap();
    let vault = MemoryVault::default();
    let p = db
        .with_conn(|c| connections::create(c, &vault, &ProviderInput { kind: ProviderKind::M3u, name: "Bench".into(), config: json!({}), secret: None }))
        .unwrap();
    let id = p.playlists[0].id.clone();
    (db, id)
}

/// Runs an import; returns the report and when finalizing (publish) started, ms.
async fn import_timed(db: &Database, playlist: &PlaylistId, spec: &SourceSpec, opts: ImportOptions) -> (ImportReport, Option<u64>) {
    let client = net::build_client().unwrap();
    let finalizing = Arc::new(std::sync::Mutex::new(None::<u64>));
    let f = Arc::clone(&finalizing);
    let report = import::run(ImportRequest {
        db,
        client: &client,
        playlist,
        spec,
        cancel: &CancellationToken::new(),
        progress: Arc::new(move |p| {
            if p.phase == tunr_lib::sources::import::ImportPhase::Finalizing {
                f.lock().unwrap().get_or_insert(p.elapsed_ms);
            }
        }),
        options: opts,
    })
    .await
    .expect("import");
    // A benchmark must never pass on a partial catalog.
    assert!(report.warnings.is_empty(), "import produced warnings: {:?}", report.warnings);
    let at = *finalizing.lock().unwrap();
    (report, at)
}

async fn import(db: &Database, playlist: &PlaylistId, spec: &SourceSpec, opts: ImportOptions) -> ImportReport {
    import_timed(db, playlist, spec, opts).await.0
}

/// Serves `body_path` from a child process so its memory is not counted here.
struct ChildServer {
    child: std::process::Child,
    url: String,
}

impl ChildServer {
    fn start(kind: &str, body_path: &Path) -> Self {
        use std::io::BufRead;
        let exe = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(exe)
            .args(["serve", kind, &body_path.display().to_string()])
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

fn percentile(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

/// Search and paging latency on the imported catalog.
fn query_latency(db: &Database, playlist: &PlaylistId) -> serde_json::Value {
    let terms = ["sport", "news 12", "cinema movie", "drama show 5", "kids", "zzzz-no-hit", "act", "world 99"];
    let mut search = Vec::new();
    for _ in 0..5 {
        for t in terms {
            let s = Instant::now();
            let hits = db.with_reader(|c| query::search(c, Some(playlist), t, 30)).unwrap();
            search.push(s.elapsed().as_secs_f64() * 1000.0);
            std::hint::black_box(hits);
        }
    }
    let mut filter = Vec::new();
    for t in terms {
        let mut q = PageQuery::new(playlist.clone());
        q.search = Some(t.into());
        q.limit = Some(100);
        let s = Instant::now();
        std::hint::black_box(db.with_reader(|c| query::channels(c, &q)).unwrap());
        filter.push(s.elapsed().as_secs_f64() * 1000.0);
    }
    // First page, then walk 20 pages deep by cursor.
    let mut q = PageQuery::new(playlist.clone());
    q.limit = Some(200);
    let s = Instant::now();
    let first = db.with_reader(|c| query::channels(c, &q)).unwrap();
    let first_ms = s.elapsed().as_secs_f64() * 1000.0;
    let mut pages = Vec::new();
    let mut cursor = first.next_cursor;
    for _ in 0..20 {
        let Some(c) = cursor.take() else { break };
        q.cursor = Some(c);
        let s = Instant::now();
        let page = db.with_reader(|conn| query::channels(conn, &q)).unwrap();
        pages.push(s.elapsed().as_secs_f64() * 1000.0);
        cursor = page.next_cursor;
    }
    let mut mq = PageQuery::new(playlist.clone());
    mq.limit = Some(200);
    mq.sort = Some(tunr_lib::catalog::SortOrder::Title);
    let s = Instant::now();
    std::hint::black_box(db.with_reader(|c| query::movies(c, &mq)).unwrap());
    let movies_title_ms = s.elapsed().as_secs_f64() * 1000.0;
    json!({
        "searchP50Ms": percentile(&mut search.clone(), 0.5),
        "searchP95Ms": percentile(&mut search, 0.95),
        "filterP50Ms": percentile(&mut filter.clone(), 0.5),
        "filterMaxMs": percentile(&mut filter, 1.0),
        "firstPageMs": first_ms,
        "nextPageP50Ms": if pages.is_empty() { 0.0 } else { percentile(&mut pages, 0.5) },
        "moviesByTitleFirstPageMs": movies_title_ms,
    })
}

fn report_line(mode: &str, n: usize, bytes: u64, wall: f64, cpu: f64, r: &ImportReport, extra: serde_json::Value) {
    let (peak, now) = proc::memory();
    let records = u64::from(r.summary.channels) + u64::from(r.summary.movies) + u64::from(r.summary.series) + u64::from(r.summary.episodes);
    println!(
        "{}",
        json!({
            "mode": mode,
            "entries": n,
            "sourceMB": (bytes as f64 / MB * 10.0).round() / 10.0,
            "records": records,
            "channels": r.summary.channels, "movies": r.summary.movies, "series": r.summary.series, "episodes": r.summary.episodes,
            "firstRecordMs": r.first_record_ms,
            "firstCommitMs": r.first_commit_ms,
            "totalSec": (wall * 100.0).round() / 100.0,
            "entriesPerSec": (n as f64 / wall).round(),
            "cpuSec": (cpu * 100.0).round() / 100.0,
            "avgCores": ((cpu / wall) * 100.0).round() / 100.0,
            "peakWorkingSetMB": (peak as f64 / MB).round(),
            "workingSetAfterMB": (now as f64 / MB).round(),
            "extra": extra,
        })
    );
}

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map_or("m3u-file", String::as_str).to_owned();
    let n: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(100_000);
    let dir = tempfile::tempdir().unwrap();

    match mode.as_str() {
        "m3u-file" | "m3u-http" => {
            let path = dir.path().join("bench.m3u");
            let bytes = write_playlist(&path, n);
            let server;
            let spec = if mode == "m3u-file" {
                SourceSpec::M3u { origin: Origin::File(path.clone()), profile: RequestProfile::default(), secret_headers: vec![] }
            } else {
                server = ChildServer::start("m3u", &path);
                SourceSpec::M3u { origin: Origin::Url(format!("{}/list.m3u", server.url)), profile: RequestProfile::default(), secret_headers: vec![] }
            };
            let (db, playlist) = fixture(dir.path());
            let cpu0 = proc::cpu_secs();
            let t = Instant::now();
            let r = import(&db, &playlist, &spec, ImportOptions::default()).await;
            let wall = t.elapsed().as_secs_f64();
            let cpu = proc::cpu_secs() - cpu0;
            let latency = query_latency(&db, &playlist);

            // Refresh of the same catalog (staged generation + atomic publish).
            let t = Instant::now();
            let (r2, finalizing_at) = import_timed(&db, &playlist, &spec, ImportOptions::default()).await;
            let refresh = t.elapsed().as_secs_f64();
            let refresh_staging = finalizing_at.map_or(refresh, |ms| ms as f64 / 1000.0);
            let db_mb = std::fs::metadata(dir.path().join("bench.db")).map(|m| m.len() as f64 / MB).unwrap_or(0.0);

            // Warm startup: reopen the database and load a first page.
            drop(db);
            let t = Instant::now();
            let db = Database::open(&dir.path().join("bench.db")).unwrap();
            let mut q = PageQuery::new(playlist.clone());
            q.limit = Some(200);
            let first = db.with_reader(|c| query::channels(c, &q)).unwrap();
            let warm_ms = t.elapsed().as_secs_f64() * 1000.0;
            assert!(!first.items.is_empty());

            // Removing the whole source (cascade + orphan purge + search index).
            let provider = db.with_conn(|c| connections::list(c)).unwrap()[0].id.clone();
            let t = Instant::now();
            db.with_conn(|c| connections::remove(c, &MemoryVault::default(), &provider)).unwrap();
            let remove_sec = t.elapsed().as_secs_f64();
            report_line(
                &mode,
                n,
                bytes,
                wall,
                cpu,
                &r,
                json!({
                    "malformed": r.summary.malformed,
                    "refreshSec": (refresh * 100.0).round() / 100.0,
                    "refreshStagingSec": (refresh_staging * 100.0).round() / 100.0,
                    "refreshPublishAndCleanupSec": ((refresh - refresh_staging) * 100.0).round() / 100.0,
                    "refreshRecords": r2.summary.channels + r2.summary.movies + r2.summary.episodes,
                    "dbMB": db_mb.round(),
                    "warmStartupFirstPageMs": (warm_ms * 10.0).round() / 10.0,
                    "removeSourceSec": (remove_sec * 100.0).round() / 100.0,
                    "query": latency,
                }),
            );
        }
        "serve" => {
            // Child-process server for the http modes: prints its URL, then serves forever.
            let kind = args.get(2).cloned().unwrap_or_default();
            let path = std::path::PathBuf::from(args.get(3).expect("body path"));
            let full = kind == "xtream-full";
            let read = |name: &str| Arc::new(std::fs::read(path.join(name)).unwrap());
            let (body, live, vod, series): (Arc<Vec<u8>>, _, _, _) = if full {
                (Arc::new(Vec::new()), read("live.json"), read("vod.json"), read("series.json"))
            } else {
                (Arc::new(std::fs::read(&path).unwrap()), Arc::default(), Arc::default(), Arc::default())
            };
            let server = TestServer::start(move |r| {
                if full {
                    match r.query_param("action").as_deref() {
                        None => Reply::text(200, r#"{"user_info":{"auth":1,"status":"Active"},"server_info":{}}"#),
                        Some("get_live_streams") => Reply::bytes(200, live.as_ref().clone()).chunked(),
                        Some("get_vod_streams") => Reply::bytes(200, vod.as_ref().clone()).chunked(),
                        Some("get_series") => Reply::bytes(200, series.as_ref().clone()).chunked(),
                        Some(_) => Reply::text(200, "[]"),
                    }
                } else if kind == "xtream" {
                    match r.query_param("action").as_deref() {
                        None => Reply::text(200, r#"{"user_info":{"auth":1,"status":"Active"},"server_info":{}}"#),
                        Some("get_live_streams") => Reply::bytes(200, body.as_ref().clone()).chunked(),
                        Some(_) => Reply::text(200, "[]"),
                    }
                } else {
                    Reply::bytes(200, body.as_ref().clone()).chunked()
                }
            })
            .await;
            println!("{}", server.base());
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        }
        "xtream" => {
            let path = dir.path().join("live.json");
            let bytes = write_xtream_body(&path, n);
            let server = ChildServer::start("xtream", &path);
            let spec = SourceSpec::Xtream {
                account: XtreamAccount { base: reqwest::Url::parse(&format!("{}/", server.url)).unwrap(), username: "u".into(), password: "p".into() },
                profile: RequestProfile::default(),
                secret_headers: vec![],
            };
            let (db, playlist) = fixture(dir.path());
            let cpu0 = proc::cpu_secs();
            let t = Instant::now();
            let r = import(&db, &playlist, &spec, ImportOptions::default()).await;
            assert_eq!(r.summary.channels as usize, n, "every channel imported");
            let wall = t.elapsed().as_secs_f64();
            report_line("xtream", n, bytes, wall, proc::cpu_secs() - cpu0, &r, json!({}));
        }
        "xtream-full" => {
            // A large real-world account's shape: 28.7k live, 85k movies, 41.7k series.
            let bytes = write_xtream_full(dir.path(), 28_700, 85_000, 41_700);
            let server = ChildServer::start("xtream-full", dir.path());
            let spec = SourceSpec::Xtream {
                account: XtreamAccount { base: reqwest::Url::parse(&format!("{}/", server.url)).unwrap(), username: "u".into(), password: "p".into() },
                profile: RequestProfile::default(),
                secret_headers: vec![],
            };
            let (db, playlist) = fixture(dir.path());
            let cpu0 = proc::cpu_secs();
            let t = Instant::now();
            let (r, finalizing_at) = import_timed(&db, &playlist, &spec, ImportOptions::default()).await;
            let wall = t.elapsed().as_secs_f64();
            let n = (r.summary.channels + r.summary.movies + r.summary.series) as usize;
            let staging = finalizing_at.map_or(wall, |ms| ms as f64 / 1000.0);
            report_line("xtream-full", n, bytes, wall, proc::cpu_secs() - cpu0, &r, json!({"stagingSec": (staging * 100.0).round() / 100.0, "finalizeSec": ((wall - staging) * 100.0).round() / 100.0}));
        }
        "batch" => {
            let path = dir.path().join("bench.m3u");
            write_playlist(&path, n);
            let spec = SourceSpec::M3u { origin: Origin::File(path), profile: RequestProfile::default(), secret_headers: vec![] };
            for rows in [500, 1_000, 2_000, 5_000, 10_000, 20_000, 50_000] {
                let sub = dir.path().join(format!("b{rows}"));
                std::fs::create_dir_all(&sub).unwrap();
                let (db, playlist) = fixture(&sub);
                let t = Instant::now();
                let r = import(&db, &playlist, &spec, ImportOptions { batch_rows: rows, first_batch_rows: rows.min(500), ..ImportOptions::default() }).await;
                let wall = t.elapsed().as_secs_f64();
                println!("{}", json!({"mode": "batch", "entries": n, "batchRows": rows, "totalSec": (wall * 100.0).round() / 100.0, "entriesPerSec": (n as f64 / wall).round(), "firstCommitMs": r.first_commit_ms}));
            }
        }
        other => panic!("unknown mode {other}"),
    }
}
