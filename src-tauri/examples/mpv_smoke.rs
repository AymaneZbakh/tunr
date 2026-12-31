//! Playback-engine smoke test (Windows). Exercises the same `MpvEngine` the
//! app uses, against a real native window, and checks that frames are
//! actually decoded and presented.
//!
//!   cargo run --example mpv_smoke -- <output-dir>
//!
//! Steps:
//!  1. Render a lavfi test pattern into a native window; require a configured
//!     video output, correct video size, advancing playback, and a
//!     window-capture screenshot (what was actually presented).
//!  2. Encode a short synthetic H.264 clip with libmpv's encoder.
//!  3. Play that clip with hwdec=auto-safe and report the hardware decoder.
//!  4. Resize the window mid-playback and capture again.
//!
//! Exits non-zero on any failed requirement.

#[cfg(windows)]
fn main() {
    imp::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("mpv_smoke only runs on Windows");
}

#[cfg(windows)]
mod imp {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use tunr_lib::playback::mpv::{MpvEngine, MpvOptions};
    use tunr_lib::playback::surface::VideoSurface;
    use tunr_lib::playback::{PlaybackEngine, PlayerState, TEST_PATTERN_SOURCE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, SetWindowPos, TranslateMessage, MSG, PM_REMOVE, SWP_NOMOVE, SWP_NOZORDER,
    };

    fn pump(for_: Duration) {
        let end = Instant::now() + for_;
        while Instant::now() < end {
            // SAFETY: standard Win32 message pump on the window-owning thread.
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_until(engine: &dyn PlaybackEngine, timeout: Duration, pred: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let end = Instant::now() + timeout;
        loop {
            let s = engine.state();
            if pred(&s) || Instant::now() >= end {
                return s;
            }
            pump(Duration::from_millis(50));
        }
    }

    fn check(ok: bool, what: &str, failures: &mut Vec<String>) {
        println!("  [{}] {what}", if ok { "PASS" } else { "FAIL" });
        if !ok {
            failures.push(what.to_owned());
        }
    }

    fn screenshot(engine: &MpvEngine, path: &Path, failures: &mut Vec<String>) {
        let p = path.display().to_string();
        let res = engine.command(&["screenshot-to-file", &p, "window"]);
        pump(Duration::from_millis(500));
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        check(res.is_ok() && size > 10_000, &format!("window screenshot written ({size} bytes) -> {p}"), failures);
    }

    pub fn main() {
        let out: PathBuf = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("tunr-smoke"));
        std::fs::create_dir_all(&out).expect("create output dir");
        let mut failures = Vec::new();

        let api = match tunr_lib::playback::ffi::load() {
            Ok(a) => a,
            Err(e) => {
                eprintln!("libmpv unavailable: {e}");
                std::process::exit(2);
            }
        };
        let (maj, min) = api.api_version();
        println!("libmpv: {} (client API {maj}.{min})", api.path.display());

        let window = VideoSurface::create_toplevel("TUNR playback smoke test", 960, 540).expect("create window");
        pump(Duration::from_millis(200));

        // 1. Test pattern -> native window.
        println!("\n[1] lavfi test pattern rendered into a native window");
        let engine = MpvEngine::new(
            MpvOptions { wid: Some(window.hwnd() as i64), hardware_decoding: true, volume: 0, extra: vec![] },
            Box::new(|_| {}),
        )
        .expect("create mpv");
        println!("  engine: {}", engine.version());
        engine.load(TEST_PATTERN_SOURCE).expect("load test pattern");
        let s = wait_until(&engine, Duration::from_secs(10), |s| s.vo_configured && s.position.unwrap_or(0.0) > 1.5);
        check(s.vo_configured, "video output configured", &mut failures);
        check(s.video_width == Some(1280) && s.video_height == Some(720), &format!("video size {:?}x{:?}", s.video_width, s.video_height), &mut failures);
        check(s.position.unwrap_or(0.0) > 1.5, &format!("playback advancing (pos {:?})", s.position), &mut failures);
        println!("  vo={:?} estimated-frame-number={:?} vo-drop-frame-count={:?}",
            engine.get_property("current-vo"), engine.get_property("estimated-frame-number"), engine.get_property("frame-drop-count"));
        screenshot(&engine, &out.join("1-test-pattern.png"), &mut failures);

        // 4. Resize while playing.
        println!("\n[4] resize while playing");
        // SAFETY: window owned by this thread.
        unsafe { SetWindowPos(window.hwnd() as _, std::ptr::null_mut(), 0, 0, 1280, 720, SWP_NOMOVE | SWP_NOZORDER) };
        pump(Duration::from_millis(800));
        let dw = engine.get_property("osd-width").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
        check(dw > 960, &format!("render target followed resize (osd-width {dw})"), &mut failures);
        screenshot(&engine, &out.join("4-after-resize.png"), &mut failures);
        drop(engine);

        // 2. Encode a synthetic H.264 clip.
        println!("\n[2] encode synthetic H.264 clip with libmpv");
        let clip = out.join("synthetic-h264.mkv");
        let _ = std::fs::remove_file(&clip);
        let mut encoded = false;
        for codec in ["libx264", "h264_mf"] {
            let enc = MpvEngine::new(
                MpvOptions {
                    wid: None,
                    hardware_decoding: false,
                    volume: 0,
                    extra: vec![
                        ("o".into(), clip.display().to_string()),
                        ("ovc".into(), codec.into()),
                        ("keep-open".into(), "no".into()),
                        ("vo".into(), "lavc".into()),
                    ],
                },
                Box::new(|_| {}),
            );
            let Ok(enc) = enc else { println!("  {codec}: not available"); continue };
            let _ = enc.load("av://lavfi:testsrc2=size=1920x1080:rate=30:duration=4");
            let st = wait_until(&enc, Duration::from_secs(60), |s| s.idle && s.media_title.is_some());
            drop(enc); // finalises the container
            let size = std::fs::metadata(&clip).map(|m| m.len()).unwrap_or(0);
            println!("  {codec}: idle={} size={size}", st.idle);
            if size > 10_000 {
                encoded = true;
                break;
            }
        }
        check(encoded, &format!("encoded {}", clip.display()), &mut failures);

        // 3. Hardware decode of the clip.
        if encoded {
            println!("\n[3] play H.264 clip with hwdec=auto-safe");
            let engine = MpvEngine::new(
                MpvOptions { wid: Some(window.hwnd() as i64), hardware_decoding: true, volume: 0, extra: vec![] },
                Box::new(|_| {}),
            )
            .expect("create mpv");
            engine.load(&clip.display().to_string()).expect("load clip");
            let s = wait_until(&engine, Duration::from_secs(10), |s| s.vo_configured && s.position.unwrap_or(0.0) > 1.0);
            println!("  codec={:?} hwdec={:?} size={:?}x{:?}", s.video_codec, s.hwdec, s.video_width, s.video_height);
            check(s.vo_configured && s.video_width == Some(1920), "H.264 clip rendered", &mut failures);
            check(s.hwdec.is_some(), &format!("hardware decoding active ({:?})", s.hwdec), &mut failures);
            screenshot(&engine, &out.join("3-h264-hwdec.png"), &mut failures);
            drop(engine);
        }

        window.destroy();
        println!();
        if failures.is_empty() {
            println!("SMOKE TEST PASSED");
        } else {
            println!("SMOKE TEST FAILED: {failures:?}");
            std::process::exit(1);
        }
    }
}
