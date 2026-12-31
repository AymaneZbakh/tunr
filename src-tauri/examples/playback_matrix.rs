//! Playbak ompatibility matrix (Windows), using the app's real engine,
//! request builder, diagnosis probe and recovery policy.
//!
//!   cargo run --example playback_matrix            (local cases only)
//!   cargo run --example playback_matrix -- --tls   (+ two public TLS checks)
//!   cargo run --example playback_matrix -- --media-out DIR   (only write the test media)
//!
//! 1. Encodes synthetic test media with libmpv (no external media): an
//!    MPEG-TS clip and HLS renditions (TS segments, fMP4 segments, AES-128
//!    encrypted), plus a hand-written master playlist.
//! 2. Serves them from a local HTTP server that enforces headers, redirects,
//!    fails on purpose (401/404/503), cuts connections and simulates a live
//!    sliding-window playlist.
//! 3. Plays every case headless (vo=null, ao=null) and checks the outcome.
//!
//! Prints PASS/FAIL per check and exits non-zero on any failure.

#[cfg(not(windows))]
fn main() {
    eprintln!("playback_matrix only runs on Windows");
}

#[cfg(windows)]
#[tokio::main(flavor = "multi_thread")]
async fn main() {
    imp::main().await;
}

#[cfg(windows)]
#[allow(clippy::result_large_err)] // test tool: Err carries the last state for the report
mod imp {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use tokio_util::sync::CancellationToken;
    use tunr_lib::net;
    use tunr_lib::playback::mpv::{MpvEngine, MpvOptions};
    use tunr_lib::playback::probe::{self, Stage};
    use tunr_lib::playback::recovery::{self, Action};
    use tunr_lib::playback::request::StreamRequest;
    use tunr_lib::playback::machine::Limits;
    use tunr_lib::playback::supervisor::{Next, Supervisor};
    use tunr_lib::playback::{PlaybackEngine, PlayerState};
    use tunr_lib::testkit::{Reply, Request, TestServer};

    const UA: &str = "TUNR-Matrix/1.0";
    const REFERER: &str = "http://referer.matrix/";
    const TOKEN: &str = "t0k-secret-123";

    struct Report {
        failures: Vec<String>,
        rows: Vec<(String, bool, String)>,
    }

    impl Report {
        fn check(&mut self, case: &str, ok: bool, detail: impl Into<String>) {
            let detail = detail.into();
            println!("  [{}] {case}: {detail}", if ok { "PASS" } else { "FAIL" });
            if !ok {
                self.failures.push(case.to_owned());
            }
            self.rows.push((case.to_owned(), ok, detail));
        }
    }

    /// A playlist is a few hundred bytes; media files are much larger.
    fn min_len(out: &Path) -> u64 {
        if out.extension().is_some_and(|e| e == "m3u8") { 40 } else { 1000 }
    }

    fn encode(out: &Path, of: &str, ofopts: &str, seconds: u32) -> bool {
        let _ = std::fs::create_dir_all(out.parent().unwrap());
        for codec in ["libx264", "h264_mf"] {
            let enc = MpvEngine::new(
                MpvOptions {
                    wid: None,
                    hardware_decoding: false,
                    volume: 0,
                    extra: vec![
                        // libavformat finds the playlist folder (where the fMP4 init segment goes)
                        // by splitting on "/" only, so give it forward slashes.
                        ("o".into(), out.display().to_string().replace('\\', "/")),
                        ("of".into(), of.into()),
                        ("ofopts".into(), ofopts.into()),
                        ("ovc".into(), codec.into()),
                        // A keyframe every 2 s so HLS segments are 2 s long.
                        ("ovcopts".into(), "g=50,keyint_min=50,bf=0".into()),
                        ("keep-open".into(), "no".into()),
                        ("vo".into(), "lavc".into()),
                        ("ao".into(), "null".into()),
                    ],
                },
                Box::new(|_| {}),
            );
            let enc = match enc {
                Ok(e) => e,
                Err(e) => {
                    println!("  {codec}: engine init failed: {e}");
                    continue;
                }
            };
            let _ = enc.load(&format!("av://lavfi:testsrc2=size=640x360:rate=25:duration={seconds}"));
            let end = Instant::now() + Duration::from_secs(90);
            while Instant::now() < end {
                let s = enc.state();
                // Idle again after the load = done (mpv clears media-title when idle).
                if s.idle && s.load_count > 0 && !s.opening {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let last = enc.state();
            drop(enc);
            if std::fs::metadata(out).map(|m| m.len()).unwrap_or(0) < min_len(out) {
                println!("  {codec} -> {}: {:?} {:?}", out.display(), last.last_error, last.last_net_error);
            }
            if std::fs::metadata(out).map(|m| m.len()).unwrap_or(0) >= min_len(out) {
                println!("  encoded {} with {codec}", out.display());
                return true;
            }
        }
        false
    }

    fn bracket(p: &Path) -> String {
        // mpv key-value lists take [..] quoting for values with special characters.
        format!("[{}]", p.display())
    }

    fn make_media(dir: &Path) -> bool {
        let mut ok = encode(&dir.join("clip.ts"), "mpegts", "", 12);
        let hls = dir.join("hls");
        ok &= encode(&hls.join("index.m3u8"), "hls", &format!("hls_time=2,hls_list_size=0,hls_segment_filename={}", bracket(&hls.join("seg%03d.ts"))), 20);
        let fmp4 = dir.join("fmp4");
        ok &= encode(
            &fmp4.join("index.m3u8"),
            "hls",
            &format!("hls_time=2,hls_list_size=0,hls_segment_type=fmp4,hls_fmp4_init_filename=init.mp4,hls_segment_filename={}", bracket(&fmp4.join("seg%03d.m4s"))),
            12,
        );
        ok &= fmp4.join("init.mp4").exists();
        let aes = dir.join("aes");
        std::fs::create_dir_all(&aes).unwrap();
        std::fs::write(aes.join("key.bin"), [0x3Au8; 16]).unwrap();
        std::fs::write(aes.join("keyinfo.txt"), format!("key.bin\n{}\n", aes.join("key.bin").display())).unwrap();
        ok &= encode(
            &aes.join("index.m3u8"),
            "hls",
            &format!("hls_time=2,hls_list_size=0,hls_key_info_file={},hls_segment_filename={}", bracket(&aes.join("keyinfo.txt")), bracket(&aes.join("seg%03d.ts"))),
            12,
        );
        std::fs::write(dir.join("master.m3u8"), "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=640x360\nhls/index.m3u8\n").unwrap();
        ok
    }

    fn file(dir: &Path, rel: &str) -> Reply {
        if rel.contains("..") {
            return Reply::status(400);
        }
        match std::fs::read(dir.join(rel)) {
            Ok(b) => Reply::bytes(200, b),
            Err(_) => Reply::status(404),
        }
    }

    /// Sliding live playlist over the HLS segments: each fetch moves on one segment.
    fn live_playlist(dir: &Path, hit: usize) -> Reply {
        let count = std::fs::read_dir(dir.join("hls")).map(|d| d.filter(|e| e.as_ref().is_ok_and(|e| e.path().extension().is_some_and(|x| x == "ts"))).count()).unwrap_or(0);
        let first = hit.min(count.saturating_sub(3));
        let mut s = format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:{first}\n");
        for i in first..(first + 3).min(count) {
            s += &format!("#EXTINF:2.0,\nseg{i:03}.ts\n");
        }
        Reply::text(200, &s).header("Content-Type", "application/vnd.apple.mpegurl")
    }

    fn handler(dir: PathBuf, other: String, violations: Arc<Mutex<Vec<String>>>) -> impl Fn(&Request) -> Reply + Send + Sync + 'static {
        move |r| {
            let p = r.path.as_str();
            if let Some(rest) = p.strip_prefix("/plain/") {
                return file(&dir, rest);
            }
            if let Some(rest) = p.strip_prefix("/hdr/") {
                let ok = r.header("user-agent").as_deref() == Some(UA)
                    && r.header("referer").as_deref() == Some(REFERER)
                    && r.header("x-matrix-token").as_deref() == Some(TOKEN);
                if !ok {
                    violations.lock().unwrap().push(format!("{p}: ua={:?} referer={:?} token={}", r.header("user-agent"), r.header("referer"), r.header("x-matrix-token").is_some()));
                    return Reply::status(403);
                }
                return file(&dir, rest);
            }
            for code in [301u16, 302, 303, 307, 308] {
                if let Some(rest) = p.strip_prefix(&format!("/r{code}/")) {
                    return Reply::redirect(code, &format!("/plain/{rest}"));
                }
            }
            if let Some(rest) = p.strip_prefix("/chain/") {
                return Reply::redirect(302, &format!("/r307/{rest}"));
            }
            if let Some(rest) = p.strip_prefix("/xo/") {
                return Reply::redirect(302, &format!("{other}/plain/{rest}"));
            }
            if p.starts_with("/auth/") {
                return Reply::status(401);
            }
            if p.starts_with("/err/") {
                return Reply::status(503);
            }
            if let Some(rest) = p.strip_prefix("/cut/") {
                let reply = file(&dir, rest);
                return if r.hit == 0 { let n = reply.body.len() / 3; reply.cut_after(n) } else { reply };
            }
            if p == "/live/index.m3u8" {
                return live_playlist(&dir, r.hit);
            }
            if let Some(rest) = p.strip_prefix("/live/") {
                return file(&dir, &format!("hls/{rest}"));
            }
            Reply::status(404)
        }
    }

    fn request(url: &str, live: bool) -> StreamRequest {
        StreamRequest {
            url: url.into(),
            user_agent: UA.into(),
            referrer: Some(REFERER.into()),
            headers: vec![("X-Matrix-Token".into(), TOKEN.into())],
            secret_headers: vec![],
            live,
            alternates: vec![],
            scrub: vec![TOKEN.into()],
            title: "matrix".into(),
        }
    }

    fn engine() -> MpvEngine {
        MpvEngine::new(
            MpvOptions {
                wid: None,
                hardware_decoding: true,
                volume: 0,
                extra: vec![("vo".into(), "null".into()), ("ao".into(), "null".into())],
            },
            Box::new(|_| {}),
        )
        .expect("create mpv")
    }

    /// Waits until the file loaded after `before` (state read just before `load_request`)
    /// passes `secs` (Ok) or fails (Err). Requiring a new load means state left over from
    /// the previous file never counts as success.
    async fn play_until(e: &MpvEngine, secs: f64, timeout: Duration, before: &PlayerState) -> Result<PlayerState, PlayerState> {
        let end = Instant::now() + timeout;
        loop {
            let s = e.state();
            if s.error_count > before.error_count {
                return Err(s);
            }
            if s.load_count > before.load_count && s.position.unwrap_or(0.0) >= secs && s.video_width.is_some() {
                return Ok(s);
            }
            if Instant::now() >= end {
                return Err(s);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn describe(s: &PlayerState) -> String {
        format!(
            "pos={:.1}s {}x{} codec={} hwdec={} err={:?} net={:?}",
            s.position.unwrap_or(0.0),
            s.video_width.unwrap_or(0),
            s.video_height.unwrap_or(0),
            s.video_codec.as_deref().unwrap_or("-"),
            s.hwdec.as_deref().unwrap_or("no"),
            s.last_error,
            s.last_net_error
        )
    }

    async fn expect_play(report: &mut Report, e: &MpvEngine, case: &str, req: &StreamRequest, secs: f64) -> bool {
        let before = e.state();
        e.load_request(req, &req.url, false).expect("load");
        match play_until(e, secs, Duration::from_secs(25), &before).await {
            Ok(s) => {
                report.check(case, true, describe(&s));
                true
            }
            Err(s) => {
                report.check(case, false, describe(&s));
                false
            }
        }
    }

    pub async fn main() {
        let tls = std::env::args().any(|a| a == "--tls");
        if std::env::var_os("MATRIX_LOG").is_some() {
            tracing_subscriber::fmt().with_env_filter("warn").init();
        }
        let dir = tempfile::tempdir().unwrap();
        let mut report = Report { failures: vec![], rows: vec![] };
        // `--media-out DIR`: only write the synthetic test media (for manual app testing).
        let args: Vec<String> = std::env::args().collect();
        if let Some(out) = args.iter().position(|a| a == "--media-out").and_then(|i| args.get(i + 1)) {
            let out = PathBuf::from(out);
            std::fs::create_dir_all(&out).unwrap();
            let ok = make_media(&out);
            println!("media in {}: {}", out.display(), if ok { "ok" } else { "FAILED" });
            std::process::exit(i32::from(!ok));
        }
        println!("[1] encode test media with libmpv");
        let media_ok = make_media(dir.path());
        report.check("test media encoded (TS, HLS-TS, HLS-fMP4, HLS-AES-128)", media_ok, dir.path().display().to_string());
        if !media_ok {
            std::process::exit(1);
        }

        let violations: Arc<Mutex<Vec<String>>> = Arc::default();
        let other = TestServer::start(handler(dir.path().to_path_buf(), String::new(), Arc::clone(&violations))).await;
        let server = TestServer::start(handler(dir.path().to_path_buf(), other.base(), Arc::clone(&violations))).await;
        let client = net::build_client().unwrap();
        let e = engine();
        let u = |p: &str| server.url(p);

        println!("\n[2] formats");
        expect_play(&mut report, &e, "MPEG-TS over HTTP", &request(&u("/plain/clip.ts"), false), 3.0).await;
        expect_play(&mut report, &e, "HLS media playlist (TS segments)", &request(&u("/plain/hls/index.m3u8"), false), 3.0).await;
        expect_play(&mut report, &e, "HLS master -> variant (relative URIs)", &request(&u("/plain/master.m3u8"), false), 3.0).await;
        expect_play(&mut report, &e, "HLS fMP4 (EXT-X-MAP init + .m4s)", &request(&u("/plain/fmp4/index.m3u8"), false), 3.0).await;
        let key_hits = server.hits("/plain/aes/key.bin");
        expect_play(&mut report, &e, "HLS AES-128 encrypted", &request(&u("/plain/aes/index.m3u8"), false), 3.0).await;
        report.check("AES-128 key fetched", server.hits("/plain/aes/key.bin") > key_hits, format!("{} key request(s)", server.hits("/plain/aes/key.bin") - key_hits));

        println!("\n[3] request headers on every request (playlist, key, segments)");
        violations.lock().unwrap().clear();
        expect_play(&mut report, &e, "UA + Referer + custom header required everywhere", &request(&u("/hdr/aes/index.m3u8"), false), 3.0).await;
        let hdr_reqs: Vec<String> = server.requests().into_iter().filter(|r| r.path.starts_with("/hdr/")).map(|r| r.path).collect();
        let saw_key = hdr_reqs.iter().any(|p| p.ends_with("key.bin"));
        let saw_seg = hdr_reqs.iter().any(|p| p.ends_with(".ts"));
        let v = violations.lock().unwrap().clone();
        report.check("headers reached playlist, key and segment requests", v.is_empty() && saw_key && saw_seg, format!("{} requests, key={saw_key}, segment={saw_seg}, violations={v:?}", hdr_reqs.len()));
        let mut no_hdr = request(&u("/hdr/clip.ts"), false);
        no_hdr.headers.clear();
        let before = e.state();
        e.load_request(&no_hdr, &no_hdr.url, false).unwrap();
        let r = play_until(&e, 2.0, Duration::from_secs(10), &before).await;
        report.check("missing header is refused (control)", r.is_err(), r.map_or_else(|s| describe(&s), |s| describe(&s)));

        println!("\n[4] redirects");
        for code in [301, 302, 303, 307, 308] {
            expect_play(&mut report, &e, &format!("redirect {code}"), &request(&u(&format!("/r{code}/clip.ts")), false), 2.0).await;
        }
        expect_play(&mut report, &e, "redirect chain 302 -> 307 -> file", &request(&u("/chain/hls/index.m3u8"), false), 2.0).await;
        let mut secret = request(&u("/xo/clip.ts"), false);
        secret.secret_headers = vec!["X-Matrix-Token".into()];
        let guarded = probe::guard_secret_headers(&client, secret.clone(), &CancellationToken::new()).await;
        let token_hits_before = other.requests().iter().filter(|r| r.header("x-matrix-token").is_some()).count();
        expect_play(&mut report, &e, "cross-origin redirect plays", &guarded, 2.0).await;
        let leaked = other.requests().iter().filter(|r| r.header("x-matrix-token").is_some()).count() - token_hits_before;
        report.check("secret header withheld from the other origin", leaked == 0 && guarded.url.starts_with(&other.base()), format!("{leaked} leaked request(s); engine URL on other origin: {}", guarded.url.starts_with(&other.base())));

        println!("\n[5] live HLS (sliding window, playlist refresh)");
        let hits_before = server.hits("/live/index.m3u8");
        expect_play(&mut report, &e, "live HLS plays", &request(&u("/live/index.m3u8"), true), 5.0).await;
        let refreshes = server.hits("/live/index.m3u8") - hits_before;
        report.check("live playlist refreshed while playing", refreshes >= 3, format!("{refreshes} playlist fetches"));

        println!("\n[6] interrupted transfer");
        expect_play(&mut report, &e, "connection cut at 1/3 then resumed (Range)", &request(&u("/cut/clip.ts"), false), 6.0).await;
        let cut = server.requests().into_iter().filter(|r| r.path == "/cut/clip.ts").collect::<Vec<_>>();
        report.check("player reconnected after the cut", cut.len() >= 2, format!("{} request(s), resume ranges: {:?}", cut.len(), cut.iter().filter_map(|r| r.header("range")).collect::<Vec<_>>()));

        println!("\n[7] failures: diagnosis and recovery decisions");
        for (case, path, stage, expect_retry) in [
            ("401 Unauthorized", "/auth/clip.ts", Stage::Authentication, false),
            ("404 Not Found", "/missing/clip.ts", Stage::Segment, false),
            ("503 Service Unavailable", "/err/clip.ts", Stage::Segment, true),
        ] {
            let req = request(&u(path), false);
            let before = e.state();
            e.load_request(&req, &req.url, false).unwrap();
            let r = play_until(&e, 1.0, Duration::from_secs(20), &before).await;
            report.check(&format!("{case}: engine reports failure"), r.is_err(), r.map_or_else(|s| describe(&s), |s| describe(&s)));
            let d = probe::diagnose(&client, &req, &CancellationToken::new()).await;
            let decision = recovery::decide(&d, &recovery::Attempt { loads: 1, ..Default::default() }, recovery::Options::default(), true);
            report.check(&format!("{case}: diagnosed at {stage:?}"), d.failed_stage == Some(stage), format!("{:?} / {}", d.failed_stage, d.message));
            let retry = matches!(decision, Action::Retry { .. });
            report.check(&format!("{case}: decision {decision:?}"), retry == expect_retry, if expect_retry { "transient: retry with backoff" } else { "no retry" });
        }

        println!("\n[8] supervised fallback: TS 404 -> HLS alternate");
        let mut req = request(&u("/missing/live.ts"), true);
        req.alternates = vec![u("/plain/hls/index.m3u8")];
        let start = e.state();
        let sup = Supervisor::default();
        let limits = Limits { open_timeout: Duration::from_secs(20), stall: Duration::from_secs(10) };
        let token = sup.begin(req.clone(), vec![], &e.state(), true, limits);
        e.load_request(&req, &req.url, false).unwrap();
        let end = Instant::now() + Duration::from_secs(30);
        let mut actions = Vec::new();
        let outcome = loop {
            let s = e.state();
            if let Some(t) = sup.observe(&s) {
                let probe_req = StreamRequest { url: t.url().to_owned(), ..t.req.clone() };
                let d = probe::diagnose(&client, &probe_req, &CancellationToken::new()).await;
                let a = t.decide(Some(&d));
                actions.push(format!("{a:?}"));
                match sup.apply(token, &a, t.cause, limits) {
                    Next::Load { req: r, url, software, .. } => e.load_request(&r, &url, software).unwrap(),
                    _ => break Err(s),
                }
            }
            if !actions.is_empty() && s.load_count > start.load_count && s.position.unwrap_or(0.0) > 2.0 && s.video_width.is_some() {
                break Ok(s);
            }
            if Instant::now() > end {
                break Err(s);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        report.check("recovered through the alternate form", outcome.is_ok(), format!("actions={actions:?} {}", outcome.map_or_else(|s| describe(&s), |s| describe(&s))));

        if tls {
            println!("\n[9] TLS certificate verification (public test hosts)");
            let req = request("https://expired.badssl.com/", false);
            let before = e.state();
            e.load_request(&req, &req.url, false).unwrap();
            let r = play_until(&e, 1.0, Duration::from_secs(20), &before).await;
            let s = r.unwrap_or_else(|s| s);
            // mpv only logs "Failed to open"; the app's probe (same TLS policy: verification
            // on) names the cause, so both must agree that the connection was refused.
            let d = probe::diagnose(&client, &req, &CancellationToken::new()).await;
            let tls_rejected = d.failure == Some(tunr_lib::net::HttpFailure::Tls);
            report.check(
                "expired certificate is rejected",
                s.error_count > before.error_count && s.load_count == before.load_count && tls_rejected,
                format!("{} / probe: {:?} {}", describe(&s), d.failure, d.message),
            );
            let req = request("https://www.example.com/", false);
            let before = e.state();
            e.load_request(&req, &req.url, false).unwrap();
            let r = play_until(&e, 1.0, Duration::from_secs(20), &before).await;
            let s = r.unwrap_or_else(|s| s);
            let net = s.last_net_error.as_deref().unwrap_or("").to_ascii_lowercase();
            report.check("valid certificate is accepted (page is not media, so the demuxer fails, not TLS)", !net.contains("certificate") && !net.contains("tls"), describe(&s));
        }

        drop(e);
        let passed = report.rows.iter().filter(|r| r.1).count();
        println!("\n{passed}/{} checks passed", report.rows.len());
        if !report.failures.is_empty() {
            println!("FAILED: {:?}", report.failures);
            std::process::exit(1);
        }
    }
}
