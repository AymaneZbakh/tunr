//! libmpv implementation of [`PlaybackEngine`].
//!
//! mpv renders natively (D3D11 via `vo=gpu-next`) into a window handle we
//! pass as `wid`. A dedicated thread drains mpv's event queue, keeps a
//! [`PlayerState`] snapshot and forwards changes to a listener.

use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::ffi::{self, cstr_to_string, MpvApi};
use super::{PlaybackEngine, PlayerCommand, PlayerState};
use super::control;
use crate::error::{AppError, AppResult};

pub type StateListener = Box<dyn Fn(&PlayerState) + Send + Sync>;

pub struct MpvOptions {
    /// Native window to render into. `None` = no video output window
    /// (used for headless work such as encoding test media).
    pub wid: Option<i64>,
    pub hardware_decoding: bool,
    pub volume: u8,
    /// Applied after the defaults, so they can override them.
    pub extra: Vec<(String, String)>,
}

impl Default for MpvOptions {
    fn default() -> Self {
        Self { wid: None, hardware_decoding: true, volume: 100, extra: Vec::new() }
    }
}

struct RawHandle(ffi::Handle);
// SAFETY: the mpv client API is documented as thread-safe for a handle; only
// `mpv_wait_event` is restricted to one thread, and only our event thread calls it.
unsafe impl Send for RawHandle {}
unsafe impl Sync for RawHandle {}

struct Inner {
    api: Arc<MpvApi>,
    handle: RawHandle,
    state: Mutex<PlayerState>,
    stop: AtomicBool,
    /// Secrets of the current stream, removed from every log line and error.
    scrub: Mutex<Option<super::request::StreamRequest>>,
    /// Hardware decoding as configured (restored after a software fallback).
    hwdec: Mutex<String>,
    /// When the current load was issued (open / first-frame timing).
    load_started: Mutex<Option<Instant>>,
    /// The core quit by itself (an encode finished, or a fatal error).
    shut_down: AtomicBool,
}

fn ms_since(t: Option<Instant>) -> Option<u32> {
    t.map(|t| u32::try_from(t.elapsed().as_millis()).unwrap_or(u32::MAX))
}

pub struct MpvEngine {
    inner: Arc<Inner>,
    event_thread: Mutex<Option<JoinHandle<()>>>,
    version: String,
    /// The last stream opened (it may hold credentials: never log it).
    last_url: Mutex<String>,
    subtitles: Mutex<control::SubtitleChoice>,
}

/// Observed properties: (name, format). Index = reply_userdata.
const OBSERVED: &[(&str, c_int)] = &[
    ("pause", ffi::FORMAT_FLAG),
    ("time-pos", ffi::FORMAT_DOUBLE),
    ("duration", ffi::FORMAT_DOUBLE),
    ("volume", ffi::FORMAT_DOUBLE),
    ("idle-active", ffi::FORMAT_FLAG),
    ("eof-reached", ffi::FORMAT_FLAG),
    ("vo-configured", ffi::FORMAT_FLAG),
    ("video-params/w", ffi::FORMAT_INT64),
    ("video-params/h", ffi::FORMAT_INT64),
    ("video-codec", ffi::FORMAT_STRING),
    ("hwdec-current", ffi::FORMAT_STRING),
    ("media-title", ffi::FORMAT_STRING),
    ("paused-for-cache", ffi::FORMAT_FLAG),
    ("seeking", ffi::FORMAT_FLAG),
    ("cache-buffering-state", ffi::FORMAT_INT64),
    ("demuxer-cache-duration", ffi::FORMAT_DOUBLE),
    ("seekable", ffi::FORMAT_FLAG),
    ("speed", ffi::FORMAT_DOUBLE),
    ("mute", ffi::FORMAT_FLAG),
    // Read as a string, mpv returns the list as JSON.
    ("track-list", ffi::FORMAT_STRING),
    ("container-fps", ffi::FORMAT_DOUBLE),
    ("video-bitrate", ffi::FORMAT_DOUBLE),
    ("audio-bitrate", ffi::FORMAT_DOUBLE),
    ("audio-codec-name", ffi::FORMAT_STRING),
    ("audio-params/channel-count", ffi::FORMAT_INT64),
    ("file-format", ffi::FORMAT_STRING),
    ("video-params/pixelformat", ffi::FORMAT_STRING),
    ("video-params/gamma", ffi::FORMAT_STRING),
    ("video-params/primaries", ffi::FORMAT_STRING),
    ("frame-drop-count", ffi::FORMAT_INT64),
    ("decoder-frame-drop-count", ffi::FORMAT_INT64),
    ("video-frame-info/interlaced", ffi::FORMAT_FLAG),
    ("deinterlace-active", ffi::FORMAT_FLAG),
];

/// Properties that change many times a second; their changes are batched
/// (sent at most every [`TIME_EMIT_INTERVAL`]) instead of each causing an update.
const VOLATILE: &[&str] = &[
    "time-pos",
    "demuxer-cache-duration",
    "cache-buffering-state",
    "video-bitrate",
    "audio-bitrate",
    "frame-drop-count",
    "decoder-frame-drop-count",
    "video-frame-info/interlaced",
];

const TIME_EMIT_INTERVAL: Duration = Duration::from_millis(250);

fn cstring(s: &str) -> AppResult<CString> {
    CString::new(s).map_err(|_| AppError::InvalidInput("string contains a NUL byte".into()))
}

impl MpvEngine {
    pub fn new(opts: MpvOptions, listener: StateListener) -> AppResult<Self> {
        let api = ffi::load()?;
        // SAFETY: mpv_create has no preconditions; NULL signals failure.
        let h = unsafe { (api.create)() };
        if h.is_null() {
            return Err(AppError::Playback("mpv_create returned NULL".into()));
        }
        let configure = || -> AppResult<()> {
            let set = |k: &str, v: &str| -> AppResult<()> {
                let (k, v) = (cstring(k)?, cstring(v)?);
                // SAFETY: h is a live handle; k and v are valid C strings.
                let rc = unsafe { (api.set_option_string)(h, k.as_ptr(), v.as_ptr()) };
                if rc < 0 {
                    return Err(AppError::Playback(format!(
                        "option {}={}: {}",
                        k.to_string_lossy(),
                        v.to_string_lossy(),
                        api.error_message(rc)
                    )));
                }
                Ok(())
            };
            set("config", "no")?; // never read the user's mpv.conf
            set("terminal", "no")?;
            set("idle", "yes")?;
            set("keep-open", "yes")?;
            set("input-default-bindings", "no")?;
            set("input-vo-keyboard", "no")?;
            // Features of mpv's scripting (its own controls, the YouTube
            // hook): off, and absent altogether from a build without Lua.
            for (k, v) in [("osc", "no"), ("ytdl", "no"), ("load-scripts", "no")] {
                match set(k, v) {
                    Err(AppError::Playback(m)) if m.ends_with(&api.error_message(ffi::ERROR_OPTION_NOT_FOUND)) => {}
                    other => other?,
                }
            }
            set("hwdec", if opts.hardware_decoding { "auto-safe" } else { "no" })?;
            // Network: verify TLS certificates, bounded waits and buffers.
            set("tls-verify", "yes")?;
            // libmpv's TLS on iOS cannot see the system's certificates: the app
            // carries them. Without the file every https stream is refused.
            #[cfg(target_os = "ios")]
            if let Some(ca) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("cacert.pem"))) {
                set("tls-ca-file", &ca.to_string_lossy())?;
            }
            set("network-timeout", "20")?;
            set("demuxer-max-bytes", "96MiB")?;
            set("demuxer-max-back-bytes", "32MiB")?;
            set("hls-bitrate", "max")?;
            set("volume", &opts.volume.min(100).to_string())?;
            if let Some(wid) = opts.wid {
                set("wid", &wid.to_string())?;
                set("vo", "gpu-next")?;
                if cfg!(target_os = "ios") {
                    // Vulkan calls, carried out by Metal.
                    set("gpu-api", "vulkan")?;
                    set("gpu-context", "moltenvk")?;
                } else {
                    set("gpu-api", "d3d11")?;
                }
                set("force-window", "yes")?;
            }
            for (k, v) in &opts.extra {
                set(k, v)?;
            }
            // SAFETY: h is live and not yet initialised.
            let rc = unsafe { (api.initialize)(h) };
            if rc < 0 {
                return Err(AppError::Playback(format!("mpv_initialize: {}", api.error_message(rc))));
            }
            let warn = cstring("warn")?;
            // SAFETY: h is live; warn is a valid C string.
            unsafe { (api.request_log_messages)(h, warn.as_ptr()) };
            for (i, (name, fmt)) in OBSERVED.iter().enumerate() {
                let n = cstring(name)?;
                // SAFETY: h is live; n is a valid C string; fmt is a valid mpv_format.
                unsafe { (api.observe_property)(h, i as u64, n.as_ptr(), *fmt) };
            }
            Ok(())
        };
        if let Err(e) = configure() {
            // SAFETY: h is live and owned by us; nothing else references it.
            unsafe { (api.terminate_destroy)(h) };
            return Err(e);
        }

        let inner = Arc::new(Inner {
            api,
            handle: RawHandle(h),
            state: Mutex::new(PlayerState { engine: "mpv".into(), attached: opts.wid.is_some(), idle: true, speed: 1.0, ..Default::default() }),
            stop: AtomicBool::new(false),
            scrub: Mutex::new(None),
            hwdec: Mutex::new(if opts.hardware_decoding { "auto-safe".into() } else { "no".into() }),
            load_started: Mutex::new(None),
            shut_down: AtomicBool::new(false),
        });
        let version = inner.get_string("mpv-version").unwrap_or_else(|| "mpv (unknown version)".into());
        let thread_inner = Arc::clone(&inner);
        let event_thread = std::thread::Builder::new()
            .name("mpv-events".into())
            .spawn(move || event_loop(&thread_inner, &listener))
            .map_err(AppError::Io)?;
        Ok(Self { inner, event_thread: Mutex::new(Some(event_thread)), version, last_url: Mutex::default(), subtitles: Mutex::default() })
    }

    /// Raw mpv command, e.g. `["screenshot-to-file", path, "window"]`.
    pub fn command(&self, args: &[&str]) -> AppResult<()> {
        self.inner.command(args)
    }

    pub fn get_property(&self, name: &str) -> Option<String> {
        self.inner.get_string(name)
    }

    pub fn set_property(&self, name: &str, value: &str) -> AppResult<()> {
        let (n, v) = (cstring(name)?, cstring(value)?);
        // SAFETY: handle is live for &self; n and v are valid C strings.
        let rc = unsafe { (self.inner.api.set_property_string)(self.inner.handle.0, n.as_ptr(), v.as_ptr()) };
        if rc < 0 {
            return Err(AppError::Playback(format!("set {name}: {}", self.inner.api.error_message(rc))));
        }
        Ok(())
    }
}

impl MpvEngine {
    /// Clears per-stream request settings so one source's headers never
    /// reach another source's server.
    fn reset_request_settings(&self) -> AppResult<()> {
        self.set_property("user-agent", crate::net::DEFAULT_USER_AGENT)?;
        self.set_property("referrer", "")?;
        self.inner.command(&["change-list", "http-header-fields", "clr", ""])?;
        self.set_property("stream-lavf-o", "")?;
        let hwdec = self.inner.hwdec.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        self.set_property("hwdec", &hwdec)
    }

    /// Marks a new load: the phase shows Opening at once (not the previous
    /// file's state) and timing restarts.
    fn begin_load(&self) {
        *self.inner.load_started.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now());
        let mut s = self.inner.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        s.opening = true;
        s.restarted = false;
        s.eof = false;
        s.position = None;
        s.duration = None;
        s.open_ms = None;
        s.first_frame_ms = None;
        s.tracks.clear();
        s.buffering_percent = None;
        s.cache_seconds = None;
    }

    /// True once the core has quit by itself (end of an encode, fatal error).
    pub fn is_shut_down(&self) -> bool {
        self.inner.shut_down.load(Ordering::SeqCst)
    }

    /// Hardware decoding preference for this and later streams.
    pub fn set_hardware_decoding(&self, enabled: bool) -> AppResult<()> {
        let v = if enabled { "auto-safe" } else { "no" };
        *self.inner.hwdec.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = v.into();
        self.set_property("hwdec", v)
    }
}

/// ffmpeg / stream messages that explain a network failure.
fn is_network_error(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    ["http error", "server returned", "failed to open", "connection refused", "connection timed out", "timed out", "unable to open", "tls", "certificate", "error number -", "end of file", "i/o error"]
        .iter()
        .any(|k| t.contains(k))
}

impl Inner {
    fn redact(&self, text: &str) -> String {
        match self.scrub.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
            Some(req) => req.redact(text),
            None => crate::logging::redact(text),
        }
    }

    fn command(&self, args: &[&str]) -> AppResult<()> {
        let owned = args.iter().map(|a| cstring(a)).collect::<AppResult<Vec<_>>>()?;
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: handle is live; ptrs is a NULL-terminated array of valid C strings.
        let rc = unsafe { (self.api.command)(self.handle.0, ptrs.as_ptr()) };
        if rc < 0 {
            return Err(AppError::Playback(format!(
                "{}: {}",
                args.first().copied().unwrap_or("command"),
                self.api.error_message(rc)
            )));
        }
        Ok(())
    }

    fn get_string(&self, name: &str) -> Option<String> {
        let n = CString::new(name).ok()?;
        // SAFETY: handle is live; returned buffer is owned by us and freed with mpv_free.
        unsafe {
            let p = (self.api.get_property_string)(self.handle.0, n.as_ptr());
            let s = cstr_to_string(p);
            if !p.is_null() {
                (self.api.free)(p.cast::<c_void>());
            }
            s
        }
    }

    fn snapshot(&self) -> PlayerState {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }
}

impl PlaybackEngine for MpvEngine {
    fn name(&self) -> &'static str {
        "mpv"
    }

    fn property(&self, name: &str) -> Option<String> {
        self.get_property(name)
    }

    fn raw_command(&self, args: &[&str]) -> AppResult<()> {
        self.command(args)
    }

    fn version(&self) -> String {
        self.version.clone()
    }

    fn load(&self, source: &str) -> AppResult<()> {
        let source = source.trim();
        if source.is_empty() {
            return Err(AppError::InvalidInput("source is empty".into()));
        }
        *self.inner.scrub.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.reset_request_settings()?;
        self.set_property("start", "none")?;
        self.set_property("speed", "1")?;
        self.begin_load();
        self.inner.command(&["loadfile", source, "replace"])?;
        self.set_property("pause", "no")
    }

    fn load_with(&self, req: &super::request::StreamRequest, url: &str, opts: &super::LoadOptions) -> AppResult<()> {
        if url.trim().is_empty() {
            return Err(AppError::InvalidInput("source is empty".into()));
        }
        let software_decode = opts.software_decode;
        *self.inner.scrub.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(req.clone());
        self.reset_request_settings()?;
        for (k, v) in &opts.properties {
            self.set_property(k, v)?;
        }
        // Speed is a movie/episode control; every stream starts at normal speed.
        self.set_property("speed", "1")?;
        match opts.start {
            Some(t) if t.is_finite() && t > 0.0 => self.set_property("start", &format!("{t:.3}"))?,
            _ => self.set_property("start", "none")?,
        }
        self.set_property("user-agent", &req.user_agent)?;
        self.set_property("referrer", req.referrer.as_deref().unwrap_or(""))?;
        for (k, v) in &req.headers {
            if k.contains([':', '\r', '\n']) || v.contains(['\r', '\n']) {
                return Err(AppError::InvalidInput(format!("invalid header '{k}'")));
            }
            // `append` adds one item verbatim (values may contain commas).
            self.inner.command(&["change-list", "http-header-fields", "append", &format!("{k}: {v}")])?;
        }
        if req.is_http() {
            // ffmpeg reconnects on dropped connections and network errors,
            // for live (streamed) and seekable inputs; applies to HLS
            // playlists, segments and keys too.
            self.set_property(
                "stream-lavf-o",
                "reconnect=1,reconnect_streamed=1,reconnect_on_network_error=1,reconnect_delay_max=4",
            )?;
        }
        if software_decode {
            self.set_property("hwdec", "no")?;
        }
        // Track numbers mean something else in another file: choose by language
        // there. A reconnect keeps the very tracks chosen.
        let last = std::mem::replace(&mut *self.last_url.lock().unwrap_or_else(std::sync::PoisonError::into_inner), url.to_owned());
        if last != url {
            let choice = self.subtitles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            self.set_property("aid", "auto")?;
            self.apply(&control::subtitle_choice_properties(&choice))?;
        }
        self.begin_load();
        self.inner.command(&["loadfile", url, "replace"])?;
        self.set_property("pause", "no")
    }

    fn execute(&self, cmd: &PlayerCommand) -> AppResult<()> {
        let finite = |v: f64, what: &str| if v.is_finite() { Ok(()) } else { Err(AppError::InvalidInput(format!("{what} must be finite"))) };
        let track = |id: &Option<i64>| id.map_or_else(|| "no".to_owned(), |i| i.to_string());
        match cmd {
            PlayerCommand::SetPaused { paused } => self.set_property("pause", if *paused { "yes" } else { "no" }),
            // The request's secrets stay known: its last log lines come after this.
            PlayerCommand::Stop => self.inner.command(&["stop"]),
            PlayerCommand::Seek { seconds } => {
                finite(*seconds, "seek target")?;
                self.inner.command(&["seek", &seconds.max(0.0).to_string(), "absolute"])
            }
            PlayerCommand::SeekRelative { seconds } => {
                finite(*seconds, "seek offset")?;
                self.inner.command(&["seek", &seconds.to_string(), "relative"])
            }
            PlayerCommand::SetVolume { volume } => {
                if !(0.0..=100.0).contains(volume) {
                    return Err(AppError::InvalidInput("volume must be 0–100".into()));
                }
                self.set_property("volume", &volume.to_string())
            }
            PlayerCommand::SetMute { muted } => self.set_property("mute", if *muted { "yes" } else { "no" }),
            PlayerCommand::SetSpeed { speed } => {
                if !control::SPEEDS.iter().any(|s| (s - speed).abs() < 1e-9) {
                    return Err(AppError::InvalidInput("unsupported playback speed".into()));
                }
                self.set_property("speed", &speed.to_string())
            }
            PlayerCommand::SelectAudio { id } => self.set_property("aid", &track(id)),
            PlayerCommand::SelectSubtitle { id } => {
                self.set_property("sid", &track(id))?;
                let choice = control::SubtitleChoice::of(*id, &self.state().tracks);
                *self.subtitles.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = choice;
                Ok(())
            }
            PlayerCommand::SetAspect { aspect } => self.apply(&control::aspect_properties(*aspect)),
            PlayerCommand::SetDeinterlace { mode } => self.set_property("deinterlace", control::deinterlace_value(*mode)),
            PlayerCommand::SetToneMapping { mode, dynamic_peak } => self.apply(&control::tone_mapping_properties(*mode, *dynamic_peak)),
            PlayerCommand::SetSubtitleStyle { style } => self.apply(&control::subtitle_properties(style)),
            // Buffering applies at the next load; the manager keeps it.
            PlayerCommand::SetBufferProfile { .. } => Ok(()),
            PlayerCommand::SetHardwareDecoding { enabled } => self.set_hardware_decoding(*enabled),
        }
    }

    fn add_subtitle(&self, path: &str, title: &str) -> AppResult<()> {
        self.inner.command(&["sub-add", path, "select", title])
    }

    fn apply(&self, properties: &[(&'static str, String)]) -> AppResult<()> {
        for (k, v) in properties {
            self.set_property(k, v)?;
        }
        Ok(())
    }

    fn state(&self) -> PlayerState {
        self.inner.snapshot()
    }
}

impl Drop for MpvEngine {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        // SAFETY: handle still live; wakeup is thread-safe.
        unsafe { (self.inner.api.wakeup)(self.inner.handle.0) };
        let thread = self.event_thread.lock().ok().and_then(|mut t| t.take());
        if let Some(t) = thread {
            let _ = t.join();
        }
        // SAFETY: the event thread has exited, so no one else uses the handle.
        unsafe { (self.inner.api.terminate_destroy)(self.inner.handle.0) };
        tracing::info!("mpv instance destroyed");
    }
}

fn event_loop(inner: &Inner, listener: &StateListener) {
    let mut last_emit = Instant::now() - TIME_EMIT_INTERVAL;
    // A volatile change is waiting to be sent.
    let mut pending = false;
    while !inner.stop.load(Ordering::SeqCst) {
        // SAFETY: only this thread calls mpv_wait_event; the event stays valid until the next call.
        let ev = unsafe { &*(inner.api.wait_event)(inner.handle.0, 0.25) };
        let mut changed = false;
        let mut time_only = false;
        match ev.event_id {
            ffi::EVENT_NONE => {
                // Quiet moment: flush a batched change so the last values are never stale.
                if pending && last_emit.elapsed() >= TIME_EMIT_INTERVAL {
                    pending = false;
                    last_emit = Instant::now();
                    listener(&inner.snapshot());
                }
                continue;
            }
            ffi::EVENT_PLAYBACK_RESTART => {
                let started = *inner.load_started.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let mut s = inner.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if !s.restarted {
                    s.restarted = true;
                    s.first_frame_ms = ms_since(started);
                }
                changed = true;
            }
            ffi::EVENT_SHUTDOWN => {
                // The core quit by itself (an encode finished, or it failed):
                // nothing more will happen on this engine.
                inner.shut_down.store(true, Ordering::SeqCst);
                let snapshot = {
                    let mut s = inner.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    s.idle = true;
                    s.opening = false;
                    s.clone()
                };
                listener(&snapshot);
                break;
            }
            ffi::EVENT_LOG_MESSAGE => {
                // SAFETY: data is a mpv_event_log_message for this event id.
                let m = unsafe { &*(ev.data as *const ffi::EventLogMessage) };
                let (prefix, text) = unsafe { (cstr_to_string(m.prefix), cstr_to_string(m.text)) };
                let prefix = prefix.unwrap_or_default();
                let text = inner.redact(text.unwrap_or_default().trim_end());
                tracing::warn!(target: "mpv", "[{prefix}] {text}");
                if is_network_error(&text) {
                    inner.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).last_net_error = Some(text);
                }
            }
            ffi::EVENT_START_FILE => {
                let mut s = inner.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                s.last_error = None;
                s.last_net_error = None;
                s.opening = true;
                s.restarted = false;
                changed = true;
            }
            ffi::EVENT_FILE_LOADED => {
                let started = *inner.load_started.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let mut s = inner.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                s.load_count += 1;
                s.opening = false;
                s.open_ms = ms_since(started);
                changed = true;
            }
            ffi::EVENT_END_FILE => {
                // SAFETY: data is a mpv_event_end_file for this event id.
                let ef = unsafe { &*(ev.data as *const ffi::EventEndFile) };
                if ef.reason == ffi::END_FILE_REASON_ERROR {
                    let msg = inner.api.error_message(ef.error);
                    tracing::warn!(error = %msg, "playback ended with error");
                    let mut s = inner.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    s.last_error = Some(msg);
                    s.error_count += 1;
                    s.opening = false;
                    changed = true;
                }
            }
            ffi::EVENT_PROPERTY_CHANGE => {
                // SAFETY: data is a mpv_event_property for this event id.
                let p = unsafe { &*(ev.data as *const ffi::EventProperty) };
                let idx = ev.reply_userdata as usize;
                if let Some((name, _)) = OBSERVED.get(idx) {
                    let mut s = inner.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    // SAFETY: format/data pair comes straight from mpv for this event.
                    unsafe { apply_property(&mut s, name, p) };
                    changed = true;
                    time_only = VOLATILE.contains(name);
                }
            }
            _ => {}
        }
        if changed && (!time_only || last_emit.elapsed() >= TIME_EMIT_INTERVAL) {
            pending = false;
            last_emit = Instant::now();
            listener(&inner.snapshot());
        } else if changed {
            pending = true;
        }
    }
}

/// # Safety
/// `p.data` must match `p.format` as delivered by mpv.
unsafe fn apply_property(s: &mut PlayerState, name: &str, p: &ffi::EventProperty) {
    let flag = || (p.format == ffi::FORMAT_FLAG && !p.data.is_null()).then(|| *(p.data as *const c_int) != 0);
    let double = || (p.format == ffi::FORMAT_DOUBLE && !p.data.is_null()).then(|| *(p.data as *const f64));
    let int = || (p.format == ffi::FORMAT_INT64 && !p.data.is_null()).then(|| *(p.data as *const i64));
    let string = || {
        (p.format == ffi::FORMAT_STRING && !p.data.is_null()).then(|| cstr_to_string(*(p.data as *const *const c_char))).flatten()
    };
    match name {
        "pause" => s.paused = flag().unwrap_or(false),
        "time-pos" => s.position = double(),
        "duration" => s.duration = double(),
        "volume" => s.volume = double(),
        "idle-active" => s.idle = flag().unwrap_or(false),
        "eof-reached" => s.eof = flag().unwrap_or(false),
        "vo-configured" => s.vo_configured = flag().unwrap_or(false),
        "video-params/w" => s.video_width = int().and_then(|v| u32::try_from(v).ok()),
        "video-params/h" => s.video_height = int().and_then(|v| u32::try_from(v).ok()),
        "video-codec" => s.video_codec = string(),
        "hwdec-current" => s.hwdec = string().filter(|v| !v.is_empty() && v != "no"),
        "media-title" => s.media_title = string(),
        "paused-for-cache" => s.paused_for_cache = flag().unwrap_or(false),
        "seeking" => s.seeking = flag().unwrap_or(false),
        "cache-buffering-state" => s.buffering_percent = int().map(|v| v.clamp(0, 100) as u8),
        "demuxer-cache-duration" => s.cache_seconds = double(),
        "seekable" => s.seekable = flag().unwrap_or(false),
        "speed" => s.speed = double().unwrap_or(1.0),
        "mute" => s.mute = flag().unwrap_or(false),
        "track-list" => s.tracks = string().map(|j| super::control::parse_tracks(&j)).unwrap_or_default(),
        "container-fps" => s.video_fps = double().filter(|v| *v > 0.0),
        "video-bitrate" => s.video_bitrate = double(),
        "audio-bitrate" => s.audio_bitrate = double(),
        "audio-codec-name" => s.audio_codec = string(),
        "audio-params/channel-count" => s.audio_channels = int().and_then(|v| u32::try_from(v).ok()),
        "file-format" => s.file_format = string(),
        "video-params/pixelformat" => s.pixel_format = string(),
        "video-params/gamma" => s.gamma = string(),
        "video-params/primaries" => s.primaries = string(),
        "frame-drop-count" => s.dropped_frames = int(),
        "decoder-frame-drop-count" => s.decoder_dropped_frames = int(),
        "video-frame-info/interlaced" => s.interlaced = flag(),
        "deinterlace-active" => s.deinterlacing = flag().unwrap_or(false),
        _ => {}
    }
    let _ = ffi::FORMAT_NONE; // NONE (property unavailable) maps to None/false above.
}
