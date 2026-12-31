//! Stage 05 playback check (Windows): drives the app's real
//! `PlaybackManager` + libmpv engine + supervisor + recovery path against
//! locally generated media served over local HTTP. No external streams.
//!
//!   cargo run --release --example player_check                 (everything)
//!   cargo run --release --example player_check -- --quick      (skip the latency matrix)
//!   cargo run --release --example player_check -- --runs 7     (latency runs per cell)
//!
//! Sections: fixtures, opening, transport controls, tracks and subtitle style,
//! picture settings (aspect, deinterlace, HDR tone mapping), decoder
//! switching, live capability gating, switching (latest request wins),
//! failure handling (404, 401, undecodable data with failover, stall),
//! closing, engine lifecycle (resource cleanup), startup latency per
//! buffer profile, and time to first frame in a real native window
//! (gpu-next / d3d11, hardware decoding).
//!
//! Prints PASS/FAIL per check and exits non-zero on any failure.

#[cfg(not(windows))]
fn main() {
    eprintln!("player_check only runs on Windows");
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
    use std::sync::{Arc, Mutex, Weak};
    use std::time::{Duration, Instant};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tunr_lib::catalog::query::PlayableRef;
    use tunr_lib::error::AppError;
    use tunr_lib::ids::ChannelVariantId;
    use tunr_lib::net;
    use tunr_lib::playback::control::{self, BufferProfile, Phase, SubtitleStyle, TrackKind};
    use tunr_lib::playback::mpv::{MpvEngine, MpvOptions};
    use tunr_lib::playback::request::StreamRequest;
    use tunr_lib::playback::supervisor::PlaybackIssue;
    use tunr_lib::playback::surface::VideoSurface;
    use tunr_lib::playback::{self as pb, LoadOptions, PictureSettings, PlaybackEngine, PlaybackManager, PlayerCommand, PlayerState};
    use tunr_lib::testkit::{Reply, Request, TestServer};

    const UA: &str = "TUNR-PlayerCheck/1.0";
    const TOKEN: &str = "pc-secret-token-42";

    // ------------------------------------------------------------------ report

    #[derive(Default)]
    struct Report {
        failures: Vec<String>,
        passed: usize,
    }

    impl Report {
        fn check(&mut self, case: &str, ok: bool, detail: impl Into<String>) {
            let detail = detail.into();
            println!("  [{}] {case}: {detail}", if ok { "PASS" } else { "FAIL" });
            if ok {
                self.passed += 1;
            } else {
                self.failures.push(case.to_owned());
            }
        }
        fn note(&self, what: impl AsRef<str>) {
            println!("  [note] {}", what.as_ref());
        }
    }

    // ---------------------------------------------------------------- fixtures

    /// Encodes `source` with libmpv's encoder (no external tools).
    fn encode(out: &Path, source: &str, opts: &[(&str, &str)], _video: bool) -> bool {
        let video = true;
        let _ = std::fs::create_dir_all(out.parent().unwrap());
        let _ = std::fs::remove_file(out);
        let codecs: &[&str] = if video { &["libx264", "h264_mf"] } else { &["-"] };
        for codec in codecs {
            let mut extra: Vec<(String, String)> = vec![
                ("o".into(), out.display().to_string().replace('\\', "/")),
                ("keep-open".into(), "no".into()),
                ("vo".into(), if video { "lavc".into() } else { "null".into() }),
                // The audio encoder waits for audio that never comes when the source has none.
                ("ao".into(), if opts.iter().any(|(k, _)| *k == "audio-files") { "lavc".into() } else { "null".into() }),
            ];
            if video {
                extra.push(("ovc".into(), (*codec).into()));
            }
            extra.extend(opts.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
            let enc = match MpvEngine::new(MpvOptions { wid: None, hardware_decoding: false, volume: 0, extra }, Box::new(|_| {})) {
                Ok(e) => e,
                Err(e) => {
                    println!("  {codec}: encoder init failed: {e}");
                    continue;
                }
            };
            let _ = enc.load(source);
            let end = Instant::now() + Duration::from_secs(120);
            while Instant::now() < end {
                let s = enc.state();
                // The encoder core shuts down at the end of the input.
                // Idle again after the one load = done (mpv clears media-title when idle).
                if enc.is_shut_down() || (s.idle && s.load_count > 0 && !s.opening) {
                    break;
                }
                if std::env::var_os("PC_DEBUG").is_some() {
                    println!("    enc: idle={} eof={} title={:?} pos={:?} opening={} loads={} errs={} shut={}", s.idle, s.eof, s.media_title, s.position, s.opening, s.load_count, s.error_count, enc.is_shut_down());
                    std::thread::sleep(Duration::from_millis(950));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let last = enc.state();
            drop(enc);
            let len = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
            if len > 1000 || (out.extension().is_some_and(|e| e == "m3u8") && len > 40) {
                println!("  encoded {} ({} KiB, {codec})", out.file_name().unwrap().to_string_lossy(), len / 1024);
                return true;
            }
            println!("  {codec} -> {}: {:?}", out.display(), last.last_error);
        }
        false
    }

    struct Fixtures {
        dir: PathBuf,
        ok: bool,
        audio_in_vod: bool,
    }

    fn make_fixtures(dir: &Path, report: &mut Report) -> Fixtures {
        println!("\n[fixtures] synthetic media encoded with libmpv");
        let gop = "g=50,keyint_min=50,bf=0";
        let tone = "av://lavfi:sine=frequency=440:duration=40";
        let mut ok = true;
        ok &= encode(
            &dir.join("vod.mp4"),
            "av://lavfi:testsrc2=size=1280x720:rate=25:duration=40",
            &[("of", "mp4"), ("ofopts", "movflags=+faststart"), ("ovcopts", gop), ("audio-files", tone), ("oac", "aac")],
            true,
        );
        ok &= encode(&dir.join("live.ts"), "av://lavfi:testsrc2=size=1280x720:rate=25:duration=30", &[("of", "mpegts"), ("ovcopts", gop)], true);
        let hls = dir.join("hls");
        let seg = format!("[{}]", hls.join("seg%03d.ts").display());
        ok &= encode(
            &hls.join("index.m3u8"),
            "av://lavfi:testsrc2=size=1280x720:rate=25:duration=24",
            &[("of", "hls"), ("ofopts", &format!("hls_time=2,hls_list_size=0,hls_segment_filename={seg}")), ("ovcopts", gop)],
            true,
        );
        // Interlaced H.264 (field-coded), like much broadcast TV.
        ok &= encode(
            &dir.join("interlaced.ts"),
            "av://lavfi:testsrc2=size=720x576:rate=25:duration=12",
            &[("of", "mpegts"), ("ovcopts", "g=50,bf=0,flags=+ilme+ildct")],
            true,
        );
        // HDR10-tagged (PQ transfer, BT.2020 primaries).
        ok &= encode(
            &dir.join("hdr.mp4"),
            "av://lavfi:testsrc2=size=1280x720:rate=25:duration=12",
            &[("of", "mp4"), ("ovcopts", "g=50,bf=0,color_primaries=bt2020,color_trc=smpte2084,colorspace=bt2020nc")],
            true,
        );
        // A second language for audio-add (audio-only encoding hangs in libmpv's encoder; carry a tiny picture).
        ok &= encode(
            &dir.join("audio_en.mkv"),
            "av://lavfi:testsrc2=size=160x90:rate=10:duration=40",
            &[("of", "matroska"), ("ovcopts", "g=50,bf=0"), ("audio-files", "av://lavfi:sine=frequency=880:duration=40"), ("oac", "aac")],
            true,
        );
        std::fs::write(
            dir.join("subs.srt"),
            "1\n00:00:00,000 --> 00:00:40,000\nTUNR subtitle check\n\n",
        )
        .unwrap();
        // Undecodable "stream": plausible size, no media inside.
        let junk: Vec<u8> = (0..400_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        std::fs::write(dir.join("junk.ts"), junk).unwrap();
        report.check("fixtures encoded", ok, dir.display().to_string());

        // Did the VOD file get its audio track?
        let probe = MpvEngine::new(
            MpvOptions { wid: None, hardware_decoding: false, volume: 0, extra: vec![("vo".into(), "null".into()), ("ao".into(), "null".into())] },
            Box::new(|_| {}),
        )
        .expect("mpv");
        let _ = probe.load(&dir.join("vod.mp4").display().to_string());
        let end = Instant::now() + Duration::from_secs(10);
        let mut audio = false;
        while Instant::now() < end {
            let s = probe.state();
            if s.tracks.iter().any(|t| t.kind == TrackKind::Video) {
                audio = s.tracks.iter().any(|t| t.kind == TrackKind::Audio);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(probe);
        Fixtures { dir: dir.to_path_buf(), ok, audio_in_vod: audio }
    }

    // ------------------------------------------------------------------ server

    fn file(dir: &Path, rel: &str) -> Reply {
        if rel.contains("..") {
            return Reply::status(400);
        }
        match std::fs::read(dir.join(rel)) {
            Ok(b) => Reply::bytes(200, b),
            Err(_) => Reply::status(404),
        }
    }

    /// Sliding live HLS window over the VOD HLS segments.
    fn live_playlist(dir: &Path, hit: usize) -> Reply {
        let count = std::fs::read_dir(dir.join("hls"))
            .map(|d| d.filter(|e| e.as_ref().is_ok_and(|e| e.path().extension().is_some_and(|x| x == "ts"))).count())
            .unwrap_or(0);
        let first = (hit / 2).min(count.saturating_sub(3));
        let mut s = format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:{first}\n");
        for i in first..(first + 3).min(count) {
            s += &format!("#EXTINF:2.0,\nseg{i:03}.ts\n");
        }
        Reply::text(200, &s).header("Content-Type", "application/vnd.apple.mpegurl")
    }

    fn handler(dir: PathBuf) -> impl Fn(&Request) -> Reply + Send + Sync + 'static {
        move |r| {
            let p = r.path.as_str();
            if let Some(rest) = p.strip_prefix("/f/") {
                return file(&dir, rest);
            }
            if p == "/livehls/index.m3u8" {
                return live_playlist(&dir, r.hit);
            }
            if let Some(rest) = p.strip_prefix("/livehls/") {
                return file(&dir, &format!("hls/{rest}"));
            }
            if p.starts_with("/auth/") {
                return Reply::status(401);
            }
            Reply::status(404)
        }
    }

    /// Serves the first `fraction` of `bytes` as an endless response, then
    /// goes silent with the connection open: a stalled live stream. Returns
    /// its address, the connections so far, and those open (now, at most).
    async fn stall_server(bytes: Arc<Vec<u8>>, fraction: f64) -> (String, Arc<Mutex<usize>>, Arc<Mutex<(usize, usize)>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(Mutex::new(0usize));
        let counter = Arc::clone(&hits);
        let open = Arc::new(Mutex::new((0usize, 0usize)));
        let open_now = Arc::clone(&open);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                *counter.lock().unwrap() += 1;
                let (bytes, open) = (Arc::clone(&bytes), Arc::clone(&open));
                {
                    let mut o = open.lock().unwrap();
                    o.0 += 1;
                    o.1 = o.1.max(o.0);
                }
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let n = (bytes.len() as f64 * fraction) as usize;
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: video/mp2t\r\nConnection: close\r\n\r\n";
                    if sock.write_all(head.as_bytes()).await.is_ok() && sock.write_all(&bytes[..n]).await.is_ok() {
                        let _ = sock.flush().await;
                        // Until the client hangs up.
                        while matches!(sock.read(&mut buf).await, Ok(n) if n > 0) {}
                    }
                    open.lock().unwrap().0 -= 1;
                });
            }
        });
        (format!("http://{addr}/stall/live.ts"), hits, open_now)
    }

    fn request(url: &str, live: bool, title: &str) -> StreamRequest {
        StreamRequest {
            url: url.into(),
            user_agent: UA.into(),
            referrer: None,
            headers: vec![("X-Check-Token".into(), TOKEN.into())],
            secret_headers: vec!["X-Check-Token".into()],
            live,
            alternates: vec![],
            scrub: vec![TOKEN.into()],
            title: title.into(),
        }
    }

    // ------------------------------------------------------------------- rig

    #[derive(Default)]
    struct Log {
        phases: Vec<(Instant, Phase)>,
        issues: Vec<PlaybackIssue>,
    }

    impl Log {
        fn push(&mut self, p: Phase) {
            if self.phases.last().map(|x| x.1) != Some(p) {
                self.phases.push((Instant::now(), p));
            }
        }
        fn since(&self, t: Instant) -> Vec<Phase> {
            self.phases.iter().filter(|x| x.0 >= t).map(|x| x.1).collect()
        }
        fn first_at(&self, t: Instant, p: Phase) -> Option<Duration> {
            self.phases.iter().find(|x| x.0 >= t && x.1 == p).map(|x| x.0 - t)
        }
    }

    /// The app's wiring, minus the window: engine events → supervisor →
    /// recovery, a 500 ms watchdog, and a log of every published phase.
    struct Rig {
        pm: Arc<PlaybackManager>,
        log: Arc<Mutex<Log>>,
        stop: tokio_util::sync::CancellationToken,
    }

    impl Rig {
        fn new(client: reqwest::Client, urls: Arc<Mutex<Vec<String>>>, hardware: bool) -> Rig {
            let pm = Arc::new(PlaybackManager::default());
            let log = Arc::new(Mutex::new(Log::default()));
            let rt = tokio::runtime::Handle::current();
            let weak: Weak<PlaybackManager> = Arc::downgrade(&pm);
            let client = Arc::new(client);
            let resolve: Arc<pb::ResolveFn> = Arc::new(move |item: PlayableRef, _cancel| {
                let urls = Arc::clone(&urls);
                Box::pin(async move {
                    let PlayableRef::Channel(ChannelVariantId(i)) = item else { return Err(AppError::InvalidInput("unexpected item".into())) };
                    let url = urls.lock().unwrap().get(i as usize).cloned().ok_or_else(|| AppError::InvalidInput("no such version".into()))?;
                    Ok(request(&url, true, &format!("fallback {i}")))
                })
            });
            let spawn_recovery = {
                let (weak, log, client, resolve, rt) = (weak.clone(), Arc::clone(&log), Arc::clone(&client), Arc::clone(&resolve), rt.clone());
                Arc::new(move |trigger| {
                    let (weak, log, client, resolve) = (weak.clone(), Arc::clone(&log), Arc::clone(&client), Arc::clone(&resolve));
                    rt.spawn(async move {
                        let Some(pm) = weak.upgrade() else { return };
                        let report = move |i: PlaybackIssue| log.lock().unwrap().issues.push(i);
                        pb::run_recovery(&pm, trigger, &client, resolve.as_ref(), &report).await;
                    });
                })
            };
            let listener = {
                let (weak, log, spawn_recovery) = (weak.clone(), Arc::clone(&log), Arc::clone(&spawn_recovery));
                Box::new(move |raw: &PlayerState| {
                    let Some(pm) = weak.upgrade() else { return };
                    if let Some(t) = pm.supervisor.observe(raw) {
                        spawn_recovery(t);
                    }
                    log.lock().unwrap().push(pm.decorate(raw.clone()).phase);
                })
            };
            let engine = MpvEngine::new(
                MpvOptions {
                    wid: None,
                    hardware_decoding: hardware,
                    volume: 0,
                    extra: vec![("vo".into(), "null".into()), ("ao".into(), "null".into())],
                },
                listener,
            )
            .expect("create mpv");
            let sink_log = Arc::clone(&log);
            let prefs = PictureSettings { hardware_decoding: hardware, dynamic_peak: true, ..PictureSettings::default() };
            pm.attach_engine(Box::new(engine), prefs, Arc::new(move |s: &PlayerState| sink_log.lock().unwrap().push(s.phase)))
                .expect("attach");
            let stop = tokio_util::sync::CancellationToken::new();
            {
                let (weak, stop, log) = (weak, stop.clone(), Arc::clone(&log));
                tokio::spawn(async move {
                    let mut every = tokio::time::interval(Duration::from_millis(500));
                    loop {
                        tokio::select! {
                            () = stop.cancelled() => return,
                            _ = every.tick() => {}
                        }
                        let Some(pm) = weak.upgrade() else { return };
                        let raw = pm.engine_state();
                        if let Some(t) = pm.supervisor.tick(Instant::now(), &raw) {
                            log.lock().unwrap().push(pm.state().phase);
                            spawn_recovery(t);
                        }
                    }
                });
            }
            Rig { pm, log, stop }
        }

        fn play(&self, req: StreamRequest, fallbacks: Vec<PlayableRef>) -> Instant {
            let t = Instant::now();
            let ticket = self.pm.begin_request();
            self.pm.play(&ticket, req, fallbacks, None).expect("play");
            t
        }

        async fn wait(&self, timeout: Duration, pred: impl Fn(&PlayerState) -> bool) -> Result<PlayerState, PlayerState> {
            let end = Instant::now() + timeout;
            loop {
                let s = self.pm.state();
                if pred(&s) {
                    return Ok(s);
                }
                if Instant::now() >= end {
                    return Err(s);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        async fn wait_playing(&self, timeout: Duration) -> Result<PlayerState, PlayerState> {
            self.wait(timeout, |s| s.phase == Phase::Playing && s.position.unwrap_or(0.0) > 0.3).await
        }

        fn prop(&self, name: &str) -> String {
            self.pm.engine_property(name).unwrap_or_else(|| "<none>".into())
        }

        fn shutdown(self) {
            self.stop.cancel();
            self.pm.shutdown();
        }
    }

    fn brief(s: &PlayerState) -> String {
        format!(
            "phase={:?} pos={:.1}/{:.1} {}x{} {} hw={} open={:?}ms ff={:?}ms err={:?}",
            s.phase,
            s.position.unwrap_or(0.0),
            s.duration.unwrap_or(0.0),
            s.video_width.unwrap_or(0),
            s.video_height.unwrap_or(0),
            s.video_codec.as_deref().unwrap_or("-").split(" / ").next().unwrap_or("-"),
            s.hwdec.as_deref().unwrap_or("no"),
            s.open_ms,
            s.first_frame_ms,
            s.last_error
        )
    }

    /// mpv reports numbers with decimals and colours with alpha; compare loosely.
    fn same(engine: &str, wanted: &str) -> bool {
        let num = |s: &str| -> Option<f64> {
            match s.split_once(':') {
                // "4:3" is reported back as 1.333333.
                Some((a, b)) => Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?),
                None => s.parse().ok(),
            }
        };
        if let (Some(a), Some(b)) = (num(engine), num(wanted)) {
            return (a - b).abs() < 1e-3;
        }
        let norm = |s: &str| {
            let s = s.trim().to_ascii_lowercase();
            // "#FFE45C" vs "#FFFFE45C" (alpha first in mpv's output).
            if s.starts_with('#') && s.len() == 9 && s[1..3] == *"ff" { format!("#{}", &s[3..]) } else { s }
        };
        norm(engine) == norm(wanted)
    }

    fn props_match(rig: &Rig, props: &[(&'static str, String)]) -> (bool, String) {
        let mut bad = Vec::new();
        for (k, v) in props {
            let got = rig.prop(k);
            if !same(&got, v) {
                bad.push(format!("{k}={got} (wanted {v})"));
            }
        }
        (bad.is_empty(), if bad.is_empty() { format!("{} properties match", props.len()) } else { bad.join(", ") })
    }

    fn median(v: &mut [f64]) -> f64 {
        v.sort_by(|a, b| a.total_cmp(b));
        if v.is_empty() { f64::NAN } else { v[v.len() / 2] }
    }

    fn process_stats() -> (u64, u64, u64) {
        // handles, threads, private bytes (KiB) of this process, via PowerShell.
        let pid = std::process::id();
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &format!("$p=Get-Process -Id {pid}; \"$($p.HandleCount) $($p.Threads.Count) $([int]($p.PrivateMemorySize64/1024))\"")])
            .output();
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
        let n: Vec<u64> = text.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        (n.first().copied().unwrap_or(0), n.get(1).copied().unwrap_or(0), n.get(2).copied().unwrap_or(0))
    }

    // ------------------------------------------------------------------- main

    pub async fn main() {
        let args: Vec<String> = std::env::args().collect();
        let quick = args.iter().any(|a| a == "--quick");
        let runs: usize = args.iter().position(|a| a == "--runs").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(5);
        let mut r = Report::default();

        match tunr_lib::playback::ffi::load() {
            Ok(api) => {
                let (maj, min) = api.api_version();
                println!("libmpv: {} (client API {maj}.{min})", api.path.display());
            }
            Err(e) => {
                eprintln!("libmpv unavailable: {e}");
                std::process::exit(2);
            }
        }

        let dir = std::env::temp_dir().join("tunr-player-check");
        let fx = make_fixtures(&dir, &mut r);
        if !fx.ok {
            println!("\nfixtures missing; stopping");
            std::process::exit(1);
        }
        let server = TestServer::start(handler(fx.dir.clone())).await;
        let u = |p: &str| server.url(p);
        let client = net::build_client().expect("http client");
        // Versions the failover resolver knows (index = ChannelVariantId).
        let versions = Arc::new(Mutex::new(vec![u("/f/live.ts"), u("/f/hls/index.m3u8")]));

        let rig = Rig::new(client.clone(), Arc::clone(&versions), true);

        // ---------------------------------------------------------- opening
        println!("\n[opening] VOD (MP4, H.264 + AAC) through the manager");
        let t = rig.play(request(&u("/f/vod.mp4"), false, "VOD check"), vec![]);
        let s = rig.wait_playing(Duration::from_secs(15)).await;
        let ok = s.is_ok();
        let s = s.unwrap_or_else(|s| s);
        r.check("VOD reaches Playing", ok, brief(&s));
        let seq = rig.log.lock().unwrap().since(t);
        let order_ok = {
            let pos = |p: Phase| seq.iter().position(|x| *x == p);
            matches!((pos(Phase::Resolving), pos(Phase::Opening), pos(Phase::Playing)), (Some(a), Some(b), Some(c)) if a < b && b < c)
        };
        r.check("phases follow engine events", order_ok, format!("{seq:?}"));
        r.check("timings reported", s.open_ms.is_some() && s.first_frame_ms.is_some() && s.resolve_ms.is_some(), format!("resolve={:?} open={:?} first frame={:?} ms", s.resolve_ms, s.open_ms, s.first_frame_ms));
        r.check("VOD capabilities", s.capabilities.seek && s.capabilities.speed && s.capabilities.video && !s.capabilities.tone_mapping, format!("{:?}", s.capabilities));
        r.check("Automatic → Stable connection for VOD", s.picture.effective_buffer == BufferProfile::StableConnection, format!("{:?}", s.picture.effective_buffer));
        r.check(
            "buffer properties applied",
            rig.prop("cache-secs").starts_with("60") && rig.prop("cache-pause-initial") == "no",
            format!("cache-secs={} cache-pause-initial={} demuxer-max-bytes={}", rig.prop("cache-secs"), rig.prop("cache-pause-initial"), rig.prop("demuxer-max-bytes")),
        );
        r.check("technical info", s.video_fps.is_some() && s.file_format.is_some() && s.pixel_format.is_some(), format!("fps={:?} format={:?} pix={:?} audio={:?}/{:?}ch", s.video_fps, s.file_format, s.pixel_format, s.audio_codec, s.audio_channels));
        r.note(format!("progressive VOD: deinterlace={} deinterlace-active={} frame interlaced={:?}", rig.prop("deinterlace"), rig.prop("deinterlace-active"), s.interlaced));
        r.check("fixture has an audio track", fx.audio_in_vod, format!("audio tracks: {}", s.tracks.iter().filter(|t| t.kind == TrackKind::Audio).count()));

        // ---------------------------------------------------------- transport
        println!("\n[transport] pause, seek, speed, volume, mute");
        rig.pm.execute(&PlayerCommand::SetPaused { paused: true }).unwrap();
        let p = rig.wait(Duration::from_secs(3), |s| s.phase == Phase::Paused).await;
        r.check("pause → Paused", p.is_ok(), format!("{:?}", p.map(|s| s.phase).unwrap_or_else(|s| s.phase)));
        rig.pm.execute(&PlayerCommand::SetPaused { paused: false }).unwrap();
        let p = rig.wait(Duration::from_secs(3), |s| s.phase == Phase::Playing).await;
        r.check("resume → Playing", p.is_ok(), "");

        let t = Instant::now();
        rig.pm.execute(&PlayerCommand::Seek { seconds: 25.0 }).unwrap();
        let p = rig.wait(Duration::from_secs(8), |s| s.phase == Phase::Playing && s.position.is_some_and(|x| (24.5..28.0).contains(&x))).await;
        let seek_ms = t.elapsed().as_millis();
        let saw_seeking = rig.log.lock().unwrap().since(t).contains(&Phase::Seeking);
        r.check("seek to 25 s", p.is_ok(), format!("pos={:.2} after {seek_ms} ms; Seeking phase seen: {saw_seeking}", p.as_ref().map(|s| s.position.unwrap_or(0.0)).unwrap_or_else(|s| s.position.unwrap_or(0.0))));
        let before = rig.pm.state().position.unwrap_or(0.0);
        rig.pm.execute(&PlayerCommand::SeekRelative { seconds: -10.0 }).unwrap();
        let p = rig.wait(Duration::from_secs(8), |s| s.phase == Phase::Playing && s.position.is_some_and(|x| x < before - 8.0)).await;
        r.check("seek back 10 s", p.is_ok(), format!("{before:.1} → {:.1}", p.as_ref().map(|s| s.position.unwrap_or(0.0)).unwrap_or_else(|s| s.position.unwrap_or(0.0))));

        rig.pm.execute(&PlayerCommand::SetSpeed { speed: 1.5 }).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let a = rig.pm.state();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let b = rig.pm.state();
        let rate = (b.position.unwrap_or(0.0) - a.position.unwrap_or(0.0)) / 2.0;
        r.check("speed 1.5×", (b.speed - 1.5).abs() < 1e-6 && (1.3..1.7).contains(&rate), format!("speed={} measured {rate:.2}×", b.speed));
        r.check("unsupported speed refused", rig.pm.execute(&PlayerCommand::SetSpeed { speed: 3.0 }).is_err(), "3.0×");
        rig.pm.execute(&PlayerCommand::SetVolume { volume: 35.0 }).unwrap();
        rig.pm.execute(&PlayerCommand::SetMute { muted: true }).unwrap();
        let v = rig.wait(Duration::from_secs(2), |s| s.mute && s.volume.is_some_and(|v| (v - 35.0).abs() < 0.5)).await;
        r.check("volume 35 + mute", v.is_ok(), format!("volume={:?} mute={}", rig.pm.state().volume, rig.pm.state().mute));
        rig.pm.execute(&PlayerCommand::SetMute { muted: false }).unwrap();
        r.check("volume out of range refused", rig.pm.execute(&PlayerCommand::SetVolume { volume: 140.0 }).is_err(), "140");

        // ---------------------------------------------------------- tracks
        println!("\n[tracks] external audio and subtitles, selection, style");
        let srt = fx.dir.join("subs.srt").display().to_string();
        let mka = fx.dir.join("audio_en.mkv").display().to_string();
        rig.pm.engine_command(&["sub-add", &srt, "auto", "Check subs", "en"]).unwrap();
        rig.pm.engine_command(&["audio-add", &mka, "auto", "English 880 Hz", "en"]).unwrap();
        let s = rig
            .wait(Duration::from_secs(5), |s| s.capabilities.audio_tracks && s.capabilities.subtitles)
            .await
            .unwrap_or_else(|s| s);
        let audio: Vec<_> = s.tracks.iter().filter(|t| t.kind == TrackKind::Audio).cloned().collect();
        let subs: Vec<_> = s.tracks.iter().filter(|t| t.kind == TrackKind::Sub).cloned().collect();
        r.check("track menus enabled", s.capabilities.audio_tracks && s.capabilities.subtitles, format!("audio {} · subtitles {}", audio.len(), subs.len()));
        if let Some(other) = audio.iter().find(|t| !t.selected) {
            rig.pm.execute(&PlayerCommand::SelectAudio { id: Some(other.id) }).unwrap();
            let ok = rig.wait(Duration::from_secs(3), |s| s.tracks.iter().any(|t| t.id == other.id && t.kind == TrackKind::Audio && t.selected)).await.is_ok();
            r.check("select audio track", ok && rig.prop("aid") == other.id.to_string(), format!("aid={} ({})", rig.prop("aid"), other.title.as_deref().unwrap_or("-")));
        } else {
            r.check("select audio track", false, "no second audio track");
        }
        if let Some(sub) = subs.first() {
            rig.pm.execute(&PlayerCommand::SelectSubtitle { id: Some(sub.id) }).unwrap();
            let on = rig.wait(Duration::from_secs(3), |s| s.tracks.iter().any(|t| t.kind == TrackKind::Sub && t.selected)).await.is_ok();
            r.check("subtitles on", on && rig.prop("sid") == sub.id.to_string(), format!("sid={} text={:?}", rig.prop("sid"), rig.pm.engine_property("sub-text")));
            rig.pm.execute(&PlayerCommand::SelectSubtitle { id: None }).unwrap();
            let off = rig.wait(Duration::from_secs(3), |s| !s.tracks.iter().any(|t| t.kind == TrackKind::Sub && t.selected)).await.is_ok();
            r.check("subtitles off", off && rig.prop("sid") == "no", format!("sid={}", rig.prop("sid")));
            rig.pm.execute(&PlayerCommand::SelectSubtitle { id: Some(sub.id) }).unwrap();
        }
        r.check("unknown track id refused", matches!(rig.pm.execute(&PlayerCommand::SelectAudio { id: Some(99) }), Err(AppError::InvalidInput(_))), "id 99");
        for style in [
            SubtitleStyle { size: control::SubtitleSize::Large, color: control::SubtitleColor::Yellow, background: control::SubtitleBackground::Box, raised: true },
            SubtitleStyle { size: control::SubtitleSize::Small, color: control::SubtitleColor::Champagne, background: control::SubtitleBackground::Shadow, raised: false },
        ] {
            rig.pm.execute(&PlayerCommand::SetSubtitleStyle { style }).unwrap();
            let (ok, detail) = props_match(&rig, &control::subtitle_properties(&style));
            r.check(&format!("subtitle style {:?}/{:?}/{:?}", style.size, style.color, style.background), ok && rig.pm.state().picture.subtitle_style == style, detail);
        }

        // ---------------------------------------------------------- picture
        println!("\n[picture] aspect, deinterlacing, HDR tone mapping");
        for aspect in [control::AspectMode::Ratio4x3, control::AspectMode::Fill, control::AspectMode::Stretch, control::AspectMode::Auto] {
            rig.pm.execute(&PlayerCommand::SetAspect { aspect }).unwrap();
            let (ok, detail) = props_match(&rig, &control::aspect_properties(aspect));
            r.check(&format!("aspect {aspect:?}"), ok, detail);
        }
        rig.play(request(&u("/f/interlaced.ts"), false, "Interlaced"), vec![]);
        let s = rig.wait(Duration::from_secs(10), |s| s.phase == Phase::Playing && s.interlaced.is_some()).await.unwrap_or_else(|s| s);
        let hw_flag = s.interlaced;
        rig.pm.execute(&PlayerCommand::SetHardwareDecoding { enabled: false }).unwrap();
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let s = rig.pm.state();
        r.note(format!("interlaced flag: hardware decode {hw_flag:?}, software decode {:?}; field-order props: tff={} vf={}", s.interlaced, rig.prop("video-frame-info/tff"), rig.prop("vf")));
        rig.pm.execute(&PlayerCommand::SetHardwareDecoding { enabled: true }).unwrap();
        r.check("interlaced source detected", s.interlaced == Some(true) || hw_flag == Some(true), format!("interlaced={:?} deinterlace={} active={}", s.interlaced, rig.prop("deinterlace"), rig.prop("deinterlace-active")));
        r.check("Automatic deinterlacing active on interlaced video", rig.prop("deinterlace") == "auto" && rig.prop("deinterlace-active") == "yes", format!("deinterlace-active={}", rig.prop("deinterlace-active")));
        rig.pm.execute(&PlayerCommand::SetDeinterlace { mode: control::DeinterlaceMode::Off }).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        r.check("deinterlacing off", rig.prop("deinterlace") == "no" && rig.prop("deinterlace-active") == "no", format!("deinterlace={} active={}", rig.prop("deinterlace"), rig.prop("deinterlace-active")));
        tokio::time::sleep(Duration::from_millis(800)).await;
        r.note(format!("with deinterlacing off: frame interlaced={:?} (raw {})", rig.pm.state().interlaced, rig.prop("video-frame-info/interlaced")));
        rig.pm.execute(&PlayerCommand::SetDeinterlace { mode: control::DeinterlaceMode::Auto }).unwrap();

        let s = rig.wait(Duration::from_secs(1), |_| true).await.unwrap_or_else(|s| s);
        r.check("tone mapping hidden for SDR", !s.capabilities.tone_mapping, format!("gamma={:?}", s.gamma));
        rig.play(request(&u("/f/hdr.mp4"), false, "HDR"), vec![]);
        let s = rig.wait(Duration::from_secs(10), |s| s.phase == Phase::Playing && s.gamma.is_some()).await.unwrap_or_else(|s| s);
        r.check("HDR (PQ) detected → tone mapping offered", s.gamma.as_deref() == Some("pq") && s.capabilities.tone_mapping, format!("gamma={:?} primaries={:?}", s.gamma, s.primaries));
        for (mode, peak) in [(control::ToneMapping::Detailed, false), (control::ToneMapping::Clip, true), (control::ToneMapping::Balanced, true)] {
            rig.pm.execute(&PlayerCommand::SetToneMapping { mode, dynamic_peak: peak }).unwrap();
            let (ok, detail) = props_match(&rig, &control::tone_mapping_properties(mode, peak));
            r.check(&format!("tone mapping {mode:?} (peak {peak})"), ok, detail);
        }
        rig.pm.execute(&PlayerCommand::SetToneMapping { mode: control::ToneMapping::Auto, dynamic_peak: true }).unwrap();

        // ---------------------------------------------------------- decoding
        println!("\n[decoding] hardware ↔ software while playing (headless)");
        rig.play(request(&u("/f/vod.mp4"), false, "Decode"), vec![]);
        let s = rig.wait_playing(Duration::from_secs(10)).await.unwrap_or_else(|s| s);
        r.note(format!("headless hwdec-current={} (hwdec={})", rig.prop("hwdec-current"), rig.prop("hwdec")));
        rig.pm.execute(&PlayerCommand::SetHardwareDecoding { enabled: false }).unwrap();
        let p0 = s.position.unwrap_or(0.0);
        let sw = rig.wait(Duration::from_secs(5), |s| s.hwdec.is_none() && s.position.unwrap_or(0.0) > p0 + 1.0).await;
        r.check("software decoding while playing", sw.is_ok() && rig.prop("hwdec") == "no", format!("hwdec={} pos {:.1}", rig.prop("hwdec"), rig.pm.state().position.unwrap_or(0.0)));
        rig.pm.execute(&PlayerCommand::SetHardwareDecoding { enabled: true }).unwrap();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        r.check("hardware decoding re-enabled", rig.prop("hwdec") != "no" && rig.pm.state().phase == Phase::Playing, format!("hwdec={} current={}", rig.prop("hwdec"), rig.prop("hwdec-current")));

        // ---------------------------------------------------------- live
        println!("\n[live] MPEG-TS and HLS: capability gating and buffer choice");
        rig.play(request(&u("/f/live.ts"), true, "Live TS"), vec![]);
        let s = rig.wait_playing(Duration::from_secs(10)).await;
        let ok = s.is_ok();
        let s = s.unwrap_or_else(|s| s);
        r.check("live TS plays", ok, brief(&s));
        r.check("live: no seek, no speed", !s.capabilities.seek && !s.capabilities.speed, format!("{:?}", s.capabilities));
        r.check("seek refused on live", matches!(rig.pm.execute(&PlayerCommand::Seek { seconds: 5.0 }), Err(AppError::InvalidInput(_))), "");
        r.check("speed refused on live", rig.pm.execute(&PlayerCommand::SetSpeed { speed: 1.5 }).is_err(), "");
        r.check("speed reset on a new stream", (s.speed - 1.0).abs() < 1e-6, format!("speed={}", s.speed));
        r.check("Automatic → Low latency for live TS", s.picture.effective_buffer == BufferProfile::LowLatency && rig.prop("demuxer-lavf-probesize") != "<none>", format!("{:?} probesize={} analyzeduration={}", s.picture.effective_buffer, rig.prop("demuxer-lavf-probesize"), rig.prop("demuxer-lavf-analyzeduration")));
        rig.play(request(&u("/livehls/index.m3u8"), true, "Live HLS"), vec![]);
        let s = rig.wait_playing(Duration::from_secs(12)).await;
        let ok = s.is_ok();
        let s = s.unwrap_or_else(|s| s);
        r.check("live HLS plays", ok && s.picture.effective_buffer == BufferProfile::Balanced, format!("{} buffer={:?}", brief(&s), s.picture.effective_buffer));
        rig.play(request(&u("/f/hls/index.m3u8"), false, "VOD HLS"), vec![]);
        let s = rig.wait_playing(Duration::from_secs(12)).await;
        r.check("VOD HLS plays and seeks", s.as_ref().is_ok_and(|s| s.capabilities.seek), brief(&s.unwrap_or_else(|s| s)));

        // ---------------------------------------------------------- switching
        println!("\n[switching] latest request wins");
        let t1 = rig.pm.begin_request();
        let t2 = rig.pm.begin_request();
        let stale = rig.pm.play(&t1, request(&u("/f/live.ts"), true, "stale"), vec![], None);
        r.check("stale request refused", matches!(stale, Err(AppError::Cancelled)) && t1.cancel.is_cancelled(), format!("{stale:?}"));
        rig.pm.play(&t2, request(&u("/f/vod.mp4"), false, "current"), vec![], None).unwrap();
        let s = rig.wait_playing(Duration::from_secs(10)).await.unwrap_or_else(|s| s);
        r.check("current request plays", s.title.as_deref() == Some("current"), brief(&s));

        let sources = [u("/f/live.ts"), u("/f/vod.mp4"), u("/f/hls/index.m3u8"), u("/f/interlaced.ts"), u("/f/hdr.mp4")];
        let t = Instant::now();
        for i in 0..12 {
            let url = &sources[i % sources.len()];
            rig.play(request(url, i % 2 == 0, &format!("zap {i}")), vec![]);
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        let last = &sources[11 % sources.len()];
        let s = rig.wait_playing(Duration::from_secs(10)).await;
        let path = rig.prop("path");
        r.check("12 rapid switches end on the last one", s.is_ok() && path == *last && rig.pm.state().title.as_deref() == Some("zap 11"), format!("path={path} in {} ms", t.elapsed().as_millis()));

        let ticket = rig.pm.begin_request();
        rig.pm.stop().unwrap();
        let late = rig.pm.play(&ticket, request(&u("/f/vod.mp4"), false, "late"), vec![], None);
        let s = rig.wait(Duration::from_secs(3), |s| s.phase == Phase::Idle).await;
        r.check("close during resolve cancels it", matches!(late, Err(AppError::Cancelled)) && s.is_ok(), format!("{late:?}"));

        // ---------------------------------------------------------- failures
        println!("\n[failures] bounded recovery, decoder failure, failover, stall");
        let t = rig.play(request(&format!("{}?token={TOKEN}", u("/missing.ts")), true, "Missing"), vec![]);
        let s = rig.wait(Duration::from_secs(30), |s| s.phase == Phase::Failed).await;
        let issues = std::mem::take(&mut rig.log.lock().unwrap().issues);
        let leaked = issues.iter().any(|i| i.message.contains(TOKEN));
        r.check("404 ends in Failed (bounded)", s.is_ok(), format!("after {} ms, {} issue reports, phases {:?}", t.elapsed().as_millis(), issues.len(), rig.log.lock().unwrap().since(t)));
        r.check("no token in issue messages", !leaked, issues.last().map(|i| i.message.clone()).unwrap_or_default());

        let t = rig.play(request(&u("/auth/live.ts"), true, "Unauthorized"), vec![]);
        let s = rig.wait(Duration::from_secs(20), |s| s.phase == Phase::Failed).await;
        let issues = std::mem::take(&mut rig.log.lock().unwrap().issues);
        let retried = server.hits("/auth/live.ts");
        r.check("401 gives up without retrying", s.is_ok() && retried <= 3, format!("{} ms, {retried} requests (load + diagnosis)", t.elapsed().as_millis()));
        let _ = issues;

        let t = rig.play(request(&u("/f/junk.ts"), true, "Undecodable"), vec![PlayableRef::Channel(ChannelVariantId(1))]);
        let s = rig.wait(Duration::from_secs(40), |s| s.phase == Phase::Playing && s.title.as_deref() == Some("fallback 1")).await;
        let issues = std::mem::take(&mut rig.log.lock().unwrap().issues);
        let actions: Vec<String> = issues.iter().filter_map(|i| i.action.as_ref().map(|a| format!("{a:?}"))).collect();
        r.check(
            "undecodable stream → software decode → failover → plays",
            s.is_ok() && actions.iter().any(|a| a.starts_with("SoftwareDecode")) && actions.iter().any(|a| a.starts_with("Failover")),
            format!("{} ms; actions {actions:?}; phases {:?}", t.elapsed().as_millis(), rig.log.lock().unwrap().since(t)),
        );

        let ts = Arc::new(std::fs::read(fx.dir.join("live.ts")).unwrap());
        let (stall_url, stall_hits, stall_open) = stall_server(Arc::clone(&ts), 0.12).await;
        let t = rig.play(request(&stall_url, true, "Stall"), vec![]);
        let started = rig.wait_playing(Duration::from_secs(10)).await.is_ok();
        let s = rig.wait(Duration::from_secs(40), |_| rig.log.lock().unwrap().issues.iter().any(|i| i.message.contains("stalled"))).await;
        let recovering = rig.log.lock().unwrap().since(t).contains(&Phase::Recovering);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let hits = *stall_hits.lock().unwrap();
        let detect = rig.log.lock().unwrap().issues.first().map(|_| t.elapsed().as_millis()).unwrap_or(0);
        r.check("stall detected and reconnected", started && s.is_ok() && recovering && hits >= 3, format!("started={started}; Recovering seen={recovering}; {hits} connections (load, diagnosis, reconnect); ~{detect} ms"));
        let peak = stall_open.lock().unwrap().1;
        r.check("stall: one connection at a time", peak == 1, format!("at most {peak} open through load, diagnosis and reconnect"));
        let issues = std::mem::take(&mut rig.log.lock().unwrap().issues);
        r.note(format!("stall issue messages: {:?}", issues.iter().map(|i| i.message.as_str()).collect::<Vec<_>>()));

        // A movie: the position survives closing the stalled stream.
        rig.play(request(&stall_url, false, "Stalled movie"), vec![]);
        let started = rig.wait_playing(Duration::from_secs(10)).await.is_ok();
        let reloaded = rig.wait(Duration::from_secs(40), |_| rig.log.lock().unwrap().issues.iter().any(|i| i.title == "Stalled movie" && i.status == "recovering")).await.is_ok();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let start = rig.prop("options/start");
        r.check("stalled movie resumes where it was", started && reloaded && start.parse::<f64>().is_ok_and(|v| v > 0.3), format!("start={start}"));
        rig.pm.stop().unwrap();
        std::mem::take(&mut rig.log.lock().unwrap().issues);

        // Connected, but nothing ever arrives.
        let (silent_url, _, silent_open) = stall_server(Arc::clone(&ts), 0.0).await;
        rig.play(request(&silent_url, true, "Silent"), vec![]);
        let seen = rig.wait(Duration::from_secs(90), |_| rig.log.lock().unwrap().issues.iter().any(|i| i.title == "Silent" && i.status != "diagnosing")).await.is_ok();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let peak = silent_open.lock().unwrap().1;
        let issues = std::mem::take(&mut rig.log.lock().unwrap().issues);
        r.check("silent stream: one connection at a time", seen && peak == 1, format!("at most {peak} open; {:?}", issues.iter().map(|i| i.message.as_str()).collect::<Vec<_>>()));
        rig.pm.stop().unwrap();

        // ------------------------------------------------------ one connection
        println!("
[one connection] the old stream closes before the next is opened");
        for round in 1..=5 {
            rig.play(request(&stall_url, true, "Old"), vec![]);
            let playing = rig.wait_playing(Duration::from_secs(10)).await.is_ok();
            let before = stall_open.lock().unwrap().0;
            let ticket = rig.pm.begin_request();
            let t = Instant::now();
            let halted = rig.pm.halt(&ticket).await;
            let took = t.elapsed();
            tokio::time::sleep(Duration::from_millis(5)).await; // the server's turn to notice
            let after = stall_open.lock().unwrap().0;
            r.check(
                &format!("switch {round}: connection closed"),
                playing && before >= 1 && after == 0 && halted.is_ok() && rig.pm.state().phase == Phase::Resolving,
                format!("open {before} → {after} in {} ms; {:?}", took.as_millis(), rig.pm.state().phase),
            );
        }

        // ---------------------------------------------------------- closing
        println!("\n[closing]");
        rig.play(request(&u("/f/vod.mp4"), false, "Close"), vec![]);
        let _ = rig.wait_playing(Duration::from_secs(10)).await;
        rig.pm.stop().unwrap();
        let s = rig.wait(Duration::from_secs(3), |s| s.phase == Phase::Idle && s.idle).await;
        r.check("stop → Idle, engine idle", s.is_ok(), format!("{:?}", rig.pm.state().phase));
        tokio::time::sleep(Duration::from_secs(2)).await;
        r.check("no recovery after stop", rig.log.lock().unwrap().issues.is_empty() && !rig.pm.supervisor.is_recovering(), "");
        let pm = Arc::clone(&rig.pm);
        rig.shutdown();
        r.check("shutdown detaches", !pm.state().attached && pm.engine_command(&["stop"]).is_err(), "");
        drop(pm);

        // ---------------------------------------------------------- lifecycle
        println!("\n[lifecycle] engine create → play → destroy: 3 warm-up + 2 × 12 cycles");
        let cycle = |i: usize| {
            let (client, versions, url) = (client.clone(), Arc::clone(&versions), u(if i % 3 == 0 { "/f/live.ts" } else { "/f/vod.mp4" }));
            async move {
                let rig = Rig::new(client, versions, i % 2 == 0);
                rig.play(request(&url, i % 3 == 0, "cycle"), vec![]);
                let _ = rig.wait_playing(Duration::from_secs(10)).await;
                rig.shutdown();
            }
        };
        for i in 0..3 {
            cycle(i).await;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let (h0, t0, m0) = process_stats();
        for i in 0..12 {
            cycle(i).await;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let (hm, tm, mm) = process_stats();
        for i in 0..12 {
            cycle(i).await;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let (h1, t1, m1) = process_stats();
        r.check(
            "no handle/thread/memory growth",
            h1 <= h0 + 40 && t1 <= t0 + 4 && m1 <= mm + 24 * 1024,
            format!("handles {h0}→{hm}→{h1}, threads {t0}→{tm}→{t1}, private {}→{}→{} MiB", m0 / 1024, mm / 1024, m1 / 1024),
        );

        // ---------------------------------------------------------- latency
        if !quick {
            println!("\n[latency] request → Playing, by buffer profile and stream type ({runs} runs, headless, local HTTP)");
            println!("  {:<18} {:<10} {:>9} {:>9} {:>9} {:>9}", "profile", "stream", "open", "1st frame", "Playing", "max");
            let rig = Rig::new(client.clone(), Arc::clone(&versions), true);
            let streams = [("live TS", u("/f/live.ts"), true), ("live HLS", u("/livehls/index.m3u8"), true), ("VOD MP4", u("/f/vod.mp4"), false), ("VOD HLS", u("/f/hls/index.m3u8"), false)];
            let mut all_ok = true;
            for profile in [BufferProfile::Automatic, BufferProfile::LowLatency, BufferProfile::Balanced, BufferProfile::StableConnection] {
                rig.pm.execute(&PlayerCommand::SetBufferProfile { profile }).unwrap();
                for (name, url, live) in &streams {
                    let (mut open, mut ff, mut playing) = (Vec::new(), Vec::new(), Vec::new());
                    for _ in 0..runs {
                        rig.pm.stop().unwrap();
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        let t = rig.play(request(url, *live, name), vec![]);
                        match rig.wait(Duration::from_secs(20), |s| s.phase == Phase::Playing).await {
                            Ok(s) => {
                                open.push(f64::from(s.open_ms.unwrap_or(0)));
                                ff.push(f64::from(s.first_frame_ms.unwrap_or(0)));
                                playing.push(rig.log.lock().unwrap().first_at(t, Phase::Playing).unwrap_or_else(|| t.elapsed()).as_secs_f64() * 1000.0);
                            }
                            Err(_) => all_ok = false,
                        }
                    }
                    let max = playing.iter().copied().fold(0.0, f64::max);
                    println!(
                        "  {:<18} {:<10} {:>7.0}ms {:>7.0}ms {:>7.0}ms {:>7.0}ms",
                        format!("{profile:?}"),
                        name,
                        median(&mut open),
                        median(&mut ff),
                        median(&mut playing),
                        max
                    );
                }
            }
            r.check("every latency run reached Playing", all_ok, "");
            rig.pm.stop().unwrap();
            rig.shutdown();
        }

        // ---------------------------------------------------------- window
        println!("\n[window] time to first frame in a native window (gpu-next, d3d11, hwdec)");
        let urls = [("live TS", u("/f/live.ts"), true), ("VOD MP4", u("/f/vod.mp4"), false), ("live HLS", u("/livehls/index.m3u8"), true)];
        let n = runs;
        let rows = tokio::task::spawn_blocking(move || window_ttff(&urls, n)).await.unwrap();
        for (name, hw, ok, mut ff, mut open) in rows {
            r.check(&format!("window: {name} renders"), ok, format!("median open {:.0} ms · first frame {:.0} ms · decoder {hw}", median(&mut open), median(&mut ff)));
        }

        println!("\n{} passed, {} failed", r.passed, r.failures.len());
        if !r.failures.is_empty() {
            println!("FAILED: {:?}", r.failures);
            std::process::exit(1);
        }
    }

    type WindowRow = (String, String, bool, Vec<f64>, Vec<f64>);

    fn pump(for_: Duration) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE};
        let end = Instant::now() + for_;
        while Instant::now() < end {
            // SAFETY: standard message pump on the window-owning thread.
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn window_ttff(urls: &[(&str, String, bool)], runs: usize) -> Vec<WindowRow> {
        let window = VideoSurface::create_toplevel("TUNR player check", 1280, 720).expect("window");
        pump(Duration::from_millis(200));
        let engine = MpvEngine::new(MpvOptions { wid: Some(window.hwnd() as i64), hardware_decoding: true, volume: 0, extra: vec![("ao".into(), "null".into())] }, Box::new(|_| {})).expect("mpv");
        let mut rows = Vec::new();
        for (name, url, live) in urls {
            let (mut ff, mut open, mut ok, mut hw) = (Vec::new(), Vec::new(), true, String::from("-"));
            for _ in 0..runs {
                let _ = engine.execute(&PlayerCommand::Stop);
                pump(Duration::from_millis(150));
                let req = request(url, *live, name);
                let plan = control::buffer_plan(BufferProfile::Automatic, *live, url.ends_with(".m3u8"));
                engine.load_with(&req, url, &LoadOptions { properties: plan.properties(), ..LoadOptions::default() }).expect("load");
                let end = Instant::now() + Duration::from_secs(15);
                let mut got = None;
                while Instant::now() < end {
                    let s = engine.state();
                    if s.first_frame_ms.is_some() && s.vo_configured {
                        got = Some(s);
                        break;
                    }
                    pump(Duration::from_millis(5));
                }
                match got {
                    Some(s) => {
                        ff.push(f64::from(s.first_frame_ms.unwrap_or(0)));
                        open.push(f64::from(s.open_ms.unwrap_or(0)));
                        pump(Duration::from_millis(400));
                        hw = engine.state().hwdec.unwrap_or_else(|| "software".into());
                    }
                    None => ok = false,
                }
            }
            rows.push(((*name).to_owned(), hw, ok, ff, open));
        }
        drop(engine);
        window.destroy();
        rows
    }
}
