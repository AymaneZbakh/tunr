//! [`PlaybackManager`]: one engine and one native surface, the request flow
//! (newest request wins), and the window bookkeeping around them.

use super::*;

struct Session {
    engine: Box<dyn PlaybackEngine>,
    /// None for a headless engine (tools and tests).
    surface: Option<native::VideoSurface>,
    /// Stops the watchdog loop.
    watch: tokio_util::sync::CancellationToken,
}

impl Session {
    fn info(&self) -> PlayerInfo {
        PlayerInfo { engine: self.engine.name().into(), version: self.engine.version() }
    }
}

/// Label of the transparent window that draws player UI over the video.
/// Native video sits above the main WebView, so HTML cannot be drawn over it
/// from the main window; an owned, transparent top-level window can, because
/// DWM blends it over whatever is beneath.
pub const OVERLAY_LABEL: &str = "player-overlay";
pub(super) const MAIN_LABEL: &str = "main";

/// The manager's own step, layered over the engine's phase.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Step {
    /// Nothing requested (or stopped).
    #[default]
    Idle,
    Resolving,
    /// A load was handed to the engine: its events decide the phase.
    Engine,
    Failed,
}

#[derive(Default)]
pub(super) struct Flow {
    pub(super) step: Step,
    pub(super) live: bool,
    pub(super) title: Option<String>,
    resolve_ms: Option<u32>,
}

pub type StateSink = std::sync::Arc<dyn Fn(&PlayerState) + Send + Sync>;

/// One play request. Only the latest ticket may start playback: a request
/// that finishes resolving after a newer one started is dropped.
#[derive(Debug, Clone)]
pub struct Ticket {
    seq: u64,
    pub cancel: tokio_util::sync::CancellationToken,
    started: std::time::Instant,
}

/// The player's bars of controls: the dock at the bottom, the tools at the top, and the open menu.
const BARS: usize = 4;

#[derive(Default)]
pub struct PlaybackManager {
    session: Mutex<Option<Session>>,
    last_rect: Mutex<Option<SurfaceRect>>,
    /// The main window's client size when `last_rect` was set (physical pixels).
    main_size: Mutex<Option<(u32, u32)>>,
    /// The player fills the window (fill or full screen): the video covers the
    /// whole client area and follows the window's size here, in one step,
    /// instead of through the page's measurements frame by frame.
    filling: std::sync::atomic::AtomicBool,
    /// The video is in the picture-in-picture window.
    pip: std::sync::atomic::AtomicBool,
    /// Held while the page's layout moves the video or its controls, so no
    /// such move (above all a "hide") lands once picture-in-picture has them.
    moving: Mutex<()>,
    /// One change in or out of picture-in-picture at a time.
    pip_turn: tokio::sync::Mutex<()>,
    /// Orders the page's position updates.
    pub bounds_seq: Newest,
    /// Orders its reports of where the bars of controls are.
    pub docks_seq: Newest,
    /// Where the overlay is on screen, while shown.
    overlay_at: Mutex<Option<ScreenRect>>,
    /// How much of the picture the dock covers, from the bottom (0 to 1).
    covered: Mutex<f64>,
    /// The bars of controls inside the overlay, while they show (at most `BARS`).
    docks: Mutex<Vec<DockRect>>,
    /// The blur under each of them.
    backdrops: Mutex<Vec<native::Backdrop>>,
    pub supervisor: supervisor::Supervisor,
    pub(super) prefs: Mutex<PictureSettings>,
    flow: Mutex<Flow>,
    /// Latest play ticket.
    seq: std::sync::atomic::AtomicU64,
    /// Cancels the latest request's resolve (network checks) when a newer one starts.
    pub(super) cancel: Mutex<tokio_util::sync::CancellationToken>,
    emit: Mutex<Option<StateSink>>,
}

pub struct AttachOptions {
    pub prefs: PictureSettings,
    pub volume: u8,
    /// Audio and subtitle languages to prefer.
    pub languages: control::Languages,
}

/// Settings applied once to a new engine (and again whenever they change).
fn session_properties(p: &PictureSettings, languages: &control::Languages) -> Vec<(&'static str, String)> {
    let mut v = control::subtitle_properties(&p.subtitle_style);
    v.extend(control::aspect_properties(p.aspect));
    v.extend(control::tone_mapping_properties(p.tone_mapping, p.dynamic_peak));
    v.push(("deinterlace", control::deinterlace_value(p.deinterlace).into()));
    v.extend(control::language_properties(languages));
    v
}

/// How far a picture held in the bottom-right corner of a window of size
/// `client` is from that corner (right, bottom); None for one that is not.
fn corner_gaps(r: SurfaceRect, client: (i32, i32)) -> Option<(i32, i32)> {
    let was = (u32::try_from(client.0).ok()?, u32::try_from(client.1).ok()?);
    keep_to_corner(r, was, was).map(|_| ((f64::from(client.0) - r.x - r.width).round() as i32, (f64::from(client.1) - r.y - r.height).round() as i32))
}

/// Where a picture held in the bottom-right corner of a window of size `was`
/// goes in one of size `now`: the same distance from that corner. None for a
/// picture that is not held there (one in its place in a page).
fn keep_to_corner(r: SurfaceRect, was: (u32, u32), now: (u32, u32)) -> Option<SurfaceRect> {
    /// How close to both edges a picture is, to be held in their corner (physical px).
    const NEAR: f64 = 96.0;
    let (right, bottom) = (f64::from(was.0) - (r.x + r.width), f64::from(was.1) - (r.y + r.height));
    let cornered = (0.0..NEAR).contains(&right) && (0.0..NEAR).contains(&bottom) && r.width < f64::from(was.0) * 0.6;
    cornered.then(|| SurfaceRect { x: f64::from(now.0) - right - r.width, y: f64::from(now.1) - bottom - r.height, ..r })
}

fn ms(d: std::time::Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX)
}

impl PlaybackManager {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Session>> {
        self.session.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn flow(&self) -> std::sync::MutexGuard<'_, Flow> {
        self.flow.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn prefs(&self) -> PictureSettings {
        *self.prefs.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn with_engine<T>(&self, f: impl FnOnce(&dyn PlaybackEngine) -> AppResult<T>) -> AppResult<T> {
        match self.lock().as_ref() {
            Some(s) => f(s.engine.as_ref()),
            None => Err(AppError::Playback("player is not attached".into())),
        }
    }

    /// Creates the native surface inside `window` and starts the engine.
    /// Idempotent: returns the existing session's info when already attached.
    pub async fn attach<R: Runtime>(&self, app: &AppHandle<R>, window: &Window<R>, opts: AttachOptions) -> AppResult<PlayerInfo> {
        if let Some(s) = self.lock().as_ref() {
            return Ok(s.info());
        }
        let parent = native::parent_handle(window)?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let _ = tx.send(native::VideoSurface::create_child(parent));
        })
        .map_err(|e| AppError::Internal(format!("main thread dispatch: {e}")))?;
        let surface = rx.await.map_err(|_| AppError::Internal("surface creation was dropped".into()))??;
        // Blurred glass under the controls (kept across sessions).
        while self.backdrops.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len() < BARS {
            let (btx, brx) = tokio::sync::oneshot::channel();
            let _ = app.run_on_main_thread(move || {
                let _ = btx.send(native::Backdrop::create(parent));
            });
            match brx.await {
                Ok(Ok(b)) => self.backdrops.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(b),
                Ok(Err(e)) => {
                    tracing::warn!("player backdrop: {e}");
                    break;
                }
                Err(_) => break,
            }
        }
        *self.prefs.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = opts.prefs;

        let listener = app.clone();
        let engine = mpv::MpvEngine::new(
            mpv::MpvOptions {
                wid: Some(surface.hwnd() as i64),
                hardware_decoding: opts.prefs.hardware_decoding,
                volume: opts.volume,
                extra: Vec::new(),
            },
            Box::new(move |raw| {
                // Recovery first, so a failed load is reported as Recovering, not Idle.
                recover_if_needed(&listener, raw);
                if let Some(app_state) = listener.try_state::<crate::state::AppState>() {
                    let _ = listener.emit(PLAYER_STATE_EVENT, app_state.playback.decorate(raw.clone()));
                }
            }),
        );
        let engine = match engine {
            Ok(e) => e,
            Err(e) => {
                let _ = app.run_on_main_thread(move || surface.destroy());
                return Err(e);
            }
        };
        if let Err(e) = engine.apply(&session_properties(&opts.prefs, &opts.languages)) {
            // A setting the engine rejects must not keep the player from starting.
            tracing::warn!("player settings not applied: {e}");
        }

        let mut guard = self.lock();
        if let Some(existing) = guard.as_ref() {
            // Lost a race with a concurrent attach; keep the first session.
            let info = existing.info();
            drop(guard);
            drop(engine);
            let _ = app.run_on_main_thread(move || surface.destroy());
            return Ok(info);
        }
        let watch = tokio_util::sync::CancellationToken::new();
        let session = Session { engine: Box::new(engine), surface: Some(surface), watch: watch.clone() };
        let info = session.info();
        *guard = Some(session);
        drop(guard);
        let emitter = app.clone();
        *self.emit.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::sync::Arc::new(move |s: &PlayerState| {
            let _ = emitter.emit(PLAYER_STATE_EVENT, s);
        }));
        spawn_watchdog(app.clone(), watch);
        ensure_overlay(app)?;
        // Bounds may have been reported (by a concurrent attach) before the overlay existed.
        self.reposition_overlay(app);
        self.place_subtitles();
        tracing::info!(engine = %info.engine, version = %info.version, "player attached");
        Ok(info)
    }

    /// Starts the engine on a layer the native iOS app made and places itself.
    /// Returns the existing session's info when there is one already.
    #[cfg(target_os = "ios")]
    pub fn attach_layer<R: Runtime>(&self, app: &AppHandle<R>, layer: i64, opts: AttachOptions) -> AppResult<PlayerInfo> {
        let mut guard = self.lock();
        if let Some(s) = guard.as_ref() {
            return Ok(s.info());
        }
        *self.prefs.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = opts.prefs;
        let listener = app.clone();
        let engine = mpv::MpvEngine::new(
            mpv::MpvOptions { wid: Some(layer), hardware_decoding: opts.prefs.hardware_decoding, volume: opts.volume, extra: Vec::new() },
            Box::new(move |raw| {
                recover_if_needed(&listener, raw);
                if let Some(app_state) = listener.try_state::<crate::state::AppState>() {
                    let _ = listener.emit(PLAYER_STATE_EVENT, app_state.playback.decorate(raw.clone()));
                }
            }),
        )?;
        if let Err(e) = engine.apply(&session_properties(&opts.prefs, &opts.languages)) {
            tracing::warn!("player settings not applied: {e}");
        }
        let watch = tokio_util::sync::CancellationToken::new();
        let session = Session { engine: Box::new(engine), surface: None, watch: watch.clone() };
        let info = session.info();
        *guard = Some(session);
        drop(guard);
        let emitter = app.clone();
        *self.emit.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::sync::Arc::new(move |s: &PlayerState| {
            let _ = emitter.emit(PLAYER_STATE_EVENT, s);
        }));
        spawn_watchdog(app.clone(), watch);
        tracing::info!(engine = %info.engine, version = %info.version, "player attached");
        Ok(info)
    }

    /// Starts or stops filling the window. Turning it on covers the client
    /// area at once; turning it off waits for the page to report the new place.
    /// `glide`: the picture moves there over a few frames (filling the app
    /// window) instead of switching at once (full screen).
    pub fn set_filling<R: Runtime>(&self, app: &AppHandle<R>, on: bool, glide: bool) -> AppResult<()> {
        if self.in_pip() {
            return Ok(());
        }
        if glide {
            self.ease();
        }
        native::clear_corner();
        self.filling.store(on, std::sync::atomic::Ordering::SeqCst);
        {
            let surface = self.lock().as_ref().and_then(|s| s.surface.as_ref().map(native::VideoSurface::hwnd));
            let overlay = app.get_webview_window(OVERLAY_LABEL).and_then(|w| native::webview_handle(&w));
            let backdrops = {
                let all = self.backdrops.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                std::array::from_fn(|i| all.get(i).map(native::Backdrop::hwnd))
            };
            native::fill_parent(surface.filter(|_| on), overlay.filter(|_| on), backdrops);
        }
        let client = self.surface().and_then(native::parent_client).map(|(w, h)| SurfaceRect { x: 0.0, y: 0.0, width: f64::from(w), height: f64::from(h) });
        match (on, client.or_else(|| client_rect(app))) {
            (true, Some(full)) => self.place(app, Some(full)),
            _ => Ok(()),
        }
    }

    fn surface(&self) -> Option<isize> {
        self.lock().as_ref().and_then(|s| s.surface.as_ref().map(native::VideoSurface::hwnd))
    }

    /// The picture's next move is eased instead of a jump.
    pub fn ease(&self) {
        if let Some(surface) = self.surface().filter(|_| !self.in_pip()) {
            native::ease(surface);
        }
    }

    /// Rounds the picture's corners (the mini player); 0 for square.
    pub fn set_round(&self, radius: f64) {
        if let (Some(surface), true) = (self.surface(), radius.is_finite()) {
            native::set_round(surface, radius.clamp(0.0, 64.0).round() as i32);
        }
    }

    pub fn in_pip(&self) -> bool {
        self.pip.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Moves the video to its own small window above other programs, or back.
    /// `focus` brings the main window forward on the way back.
    /// Says whether that changed anything.
    pub async fn set_pip<R: Runtime>(&self, app: &AppHandle<R>, on: bool, focus: bool) -> AppResult<bool> {
        let _turn = self.pip_turn.lock().await;
        if on == self.in_pip() {
            return Ok(false);
        }
        let surface = self.surface().ok_or_else(|| AppError::Playback("player is not attached".into()))?;
        let main = app.get_webview_window(MAIN_LABEL).ok_or_else(|| AppError::Internal("main window missing".into()))?;
        let parent = native::webview_handle(&main).ok_or_else(|| AppError::Internal("main window has no handle".into()))?;
        let overlay = app.get_webview_window(OVERLAY_LABEL).and_then(|w| native::webview_handle(&w));
        if on {
            {
                // Before it moves: what the page still reports is for the main window.
                let _moving = self.moving.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                self.pip.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            self.filling.store(false, std::sync::atomic::Ordering::SeqCst);
            native::fill_parent(None, None, [None; BARS]);
            native::clear_corner();
            self.set_round(0.0);
            let _ = self.set_docks(app, Vec::new(), 0.0);
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = app.run_on_main_thread(move || {
            let r = if on {
                native::pip_enter(surface, overlay, parent)
            } else {
                native::pip_exit(surface, overlay, parent);
                Ok(())
            };
            let _ = tx.send(r);
        });
        let r = match sent {
            Ok(()) => rx.await.unwrap_or_else(|_| Err(AppError::Internal("picture-in-picture was dropped".into()))),
            Err(e) => Err(AppError::Internal(format!("main thread dispatch: {e}"))),
        };
        if !on || r.is_err() {
            self.pip.store(false, std::sync::atomic::Ordering::SeqCst);
            // Hidden until the page reports where it goes.
            *self.last_rect.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            *self.overlay_at.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        }
        if !on && focus {
            #[cfg(desktop)]
            let _ = main.unminimize();
            let _ = main.show();
            let _ = main.set_focus();
        }
        // Whoever asked for it, the page follows.
        let _ = app.emit(super::PLAYER_PIP_EVENT, self.in_pip());
        r.map(|()| true)
    }

    pub fn set_bounds<R: Runtime>(&self, app: &AppHandle<R>, rect: Option<SurfaceRect>) -> AppResult<()> {
        if self.in_pip() {
            return Ok(());
        }
        // While filling, a reported rectangle (possibly measured before the
        // window finished changing size) is replaced by the window's own size,
        // read from the window now: the library's record of it lags a resize
        // (leaving full screen, the picture went back to full size for a frame).
        let rect = match rect {
            Some(_) if self.filling.load(std::sync::atomic::Ordering::SeqCst) => self
                .surface()
                .and_then(native::parent_client)
                .map(|(w, h)| SurfaceRect { x: 0.0, y: 0.0, width: f64::from(w), height: f64::from(h) })
                .or_else(|| client_rect(app))
                .or(rect),
            other => other,
        };
        self.place(app, rect)
    }

    fn place<R: Runtime>(&self, app: &AppHandle<R>, rect: Option<SurfaceRect>) -> AppResult<()> {
        if let Some(r) = rect {
            let valid = [r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite()) && r.width >= 0.0 && r.height >= 0.0;
            if !valid {
                return Err(AppError::InvalidInput("invalid surface rectangle".into()));
            }
        }
        // The corner player is held by its distance from the corner, placed as
        // the window is at each step of a resize (see `native::VideoSurface::set_corner`).
        // Not while it glides into place, or while the picture fills the window.
        let held = match (rect, self.surface()) {
            (Some(r), Some(s)) if !self.filling.load(std::sync::atomic::Ordering::SeqCst) && !native::easing_now(s) => {
                native::parent_client(s).and_then(|now| corner_gaps(r, now))
            }
            _ => None,
        };
        // Looked up first: it may wait for the main thread, which must not find `moving` taken.
        let overlay = held.and_then(|_| app.get_webview_window(OVERLAY_LABEL)).and_then(|w| native::webview_handle(&w));
        {
            let _moving = self.moving.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.in_pip() {
                return Ok(());
            }
            match self.lock().as_ref() {
                Some(s) => match (&s.surface, held, rect) {
                    (Some(surface), Some((right, bottom)), Some(r)) => {
                        surface.set_corner(right, bottom, r.width.round() as i32, r.height.round() as i32, overlay);
                    }
                    (Some(surface), _, _) => surface.set_bounds(rect),
                    (None, _, _) => return Ok(()),
                },
                None => return Err(AppError::Playback("player is not attached".into())),
            }
        }
        *self.last_rect.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = rect;
        // The window's size as the window has it now (the library's own
        // record lags a resize).
        let size = self.surface().and_then(native::parent_client).map(|(w, h)| (w as u32, h as u32)).or_else(|| {
            app.get_webview_window(MAIN_LABEL).and_then(|m| m.inner_size().ok()).map(|s| (s.width, s.height))
        });
        if size.is_some() {
            *self.main_size.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = size;
        }
        self.place_overlay(app, rect)
    }

    fn place_overlay<R: Runtime>(&self, app: &AppHandle<R>, rect: Option<SurfaceRect>) -> AppResult<()> {
        let Some(overlay) = app.get_webview_window(OVERLAY_LABEL) else { return Ok(()) };
        // The controls never reach past the app window (the picture is clipped
        // by it; the controls' own window is not). A box bigger than the window
        // was measured before it shrank: leaving full screen, the page reports
        // its old size for a frame, and the controls showed outside the window.
        let rect = rect.map(|r| match self.surface().and_then(native::parent_client) {
            Some((w, h)) => SurfaceRect {
                width: r.width.min((f64::from(w) - r.x).max(1.0)),
                height: r.height.min((f64::from(h) - r.y).max(1.0)),
                ..r
            },
            None => r,
        });
        let at = match rect {
            Some(r) => {
                let main = app
                    .get_webview_window(MAIN_LABEL)
                    .ok_or_else(|| AppError::Internal("main window missing".into()))?;
                let origin = main.inner_position().map_err(|e| AppError::Internal(format!("main window: {e}")))?;
                Some(ScreenRect {
                    x: origin.x + r.x.round() as i32,
                    y: origin.y + r.y.round() as i32,
                    width: r.width.round().max(1.0) as i32,
                    height: r.height.round().max(1.0) as i32,
                })
            }
            None => None,
        };
        let was = std::mem::replace(&mut *self.overlay_at.lock().unwrap_or_else(std::sync::PoisonError::into_inner), at);
        if was.map(|w| (w.width, w.height)) != at.map(|a| (a.width, a.height)) {
            // Hidden first: the page draws the dock at its new place a few
            // frames after the resize, and the blur waits for that.
            for b in self.backdrops.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter() {
                b.hide_now();
            }
        }
        // Looked up first: it may wait for the main thread, which must not find `moving` taken.
        let handle = native::webview_handle(&overlay);
        let placed = {
            let _moving = self.moving.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.in_pip() {
                return Ok(());
            }
            handle.is_some_and(|h| native::place_window(h, at.map(|a| (a.x, a.y, a.width, a.height))))
        };
        if !placed {
            move_overlay(&overlay, at)?;
        }
        self.place_backdrops(app);
        Ok(())
    }

    /// The bars of controls moved, resized, appeared or hid (none).
    /// `covered` is how much of the picture the dock takes, or is about to,
    /// from the bottom (0 to 1): subtitles move out of its way first.
    /// Says whether a blur can be drawn under them.
    pub fn set_docks<R: Runtime>(&self, app: &AppHandle<R>, docks: Vec<DockRect>, covered: f64) -> AppResult<bool> {
        let valid = docks.iter().all(|d| {
            [d.left, d.right, d.bottom, d.height, d.radius, d.viewport_width, d.viewport_height]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.0 && *v < 100_000.0)
        });
        if !valid || docks.len() > BARS || !(0.0..=1.0).contains(&covered) {
            return Err(AppError::InvalidInput("invalid dock rectangle".into()));
        }
        let was = std::mem::replace(&mut *self.covered.lock().unwrap_or_else(std::sync::PoisonError::into_inner), covered);
        if was != covered {
            self.place_subtitles();
        }
        *self.docks.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = docks;
        self.place_backdrops(app);
        Ok(self.blurs())
    }

    /// Whether a blur can be drawn under the bars.
    pub fn blurs(&self) -> bool {
        let backdrops = self.backdrops.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        !backdrops.is_empty() && backdrops.iter().all(native::Backdrop::blurs)
    }

    /// Puts subtitles at the bottom, or above the dock while it shows.
    fn place_subtitles(&self) {
        let covered = *self.covered.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let pos = control::subtitle_position(self.prefs().subtitle_style.raised, covered);
        // Nothing to place without a player.
        let _ = self.with_engine(|e| e.apply(&[("sub-pos", pos.to_string())]));
    }

    /// Puts the blur under each bar (or hides it), on the main thread.
    fn place_backdrops<R: Runtime>(&self, app: &AppHandle<R>) {
        /// Under a bar: `o` is where the overlay is on screen.
        fn under(o: ScreenRect, d: &DockRect) -> Option<native::Placement> {
            if !d.fits(o.width, o.height) {
                return None;
            }
            let width = o.width - (d.left + d.right).round() as i32;
            let height = d.height.round() as i32;
            (width > 0 && height > 0).then(|| native::Placement {
                x: o.x + d.left.round() as i32,
                y: o.y + o.height - (d.bottom + d.height).round() as i32,
                width,
                height,
            })
        }
        let shown = self.overlay_at.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some();
        let none = self.docks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty();
        if !shown || none {
            // Hiding can't wait for the window thread (busiest while the overlay resizes).
            for b in self.backdrops.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter() {
                b.hide_now();
            }
        }
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let Some(state) = handle.try_state::<crate::state::AppState>() else { return };
            let above = handle.get_webview_window(OVERLAY_LABEL).and_then(|w| native::webview_handle(&w));
            // Placed where the overlay was last sent, once it really has that
            // size: a resize still on its way, or one the window made natively
            // ahead of `overlay_at` while filling, keeps it hidden until they agree
            // (the page reports the dock again after every resize).
            let pm = &state.playback;
            let meant = *pm.overlay_at.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let docks = pm.docks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            let real = above.and_then(native::window_rect);
            let at = meant.filter(|m| real.is_some_and(|(_, _, w, h)| (w, h) == (m.width, m.height)));
            for (i, b) in pm.backdrops.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut().enumerate() {
                match (at.and_then(|m| under(m, docks.get(i)?)), above) {
                    (Some(p), Some(above)) => b.place(Some(p), above),
                    _ => b.place(None, 0),
                }
            }
        });
    }

    /// The main window was resized (full screen, maximise). When the video
    /// fills the window, it follows at once instead of waiting a frame or two
    /// for the page to measure and report the new size.
    pub fn follow_main_resize<R: Runtime>(&self, app: &AppHandle<R>, size: PhysicalSize<u32>) {
        if self.in_pip() {
            return;
        }
        let rect = *self.last_rect.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.filling.load(std::sync::atomic::Ordering::SeqCst) {
            // The window's size now: a late event can carry an older one (leaving
            // full screen, the picture went back to full size for a frame).
            let (w, h) = self.surface().and_then(native::parent_client).map_or((size.width, size.height), |(w, h)| (w as u32, h as u32));
            if rect.is_some() && w > 0 && h > 0 {
                let full = SurfaceRect { x: 0.0, y: 0.0, width: f64::from(w), height: f64::from(h) };
                if let Err(e) = self.place(app, Some(full)) {
                    tracing::debug!("follow resize: {e}");
                }
            }
            return;
        }
        let previous = *self.main_size.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (Some(r), Some((w, h))) = (rect, previous) else { return };
        let fills = r.x.abs() < 1.5 && r.y.abs() < 1.5 && (r.width - f64::from(w)).abs() < 2.5 && (r.height - f64::from(h)).abs() < 2.5;
        // The corner player keeps to the bottom-right corner as the window
        // changes size, at once: the page reports its new place only once it
        // has laid itself out again, which a large library can hold up for a
        // while (the picture stayed where an older size had put it).
        // Held in the corner, it already follows the window in the window's
        // own size change; moving it from here too, with sizes read at other
        // moments, knocked it out of place for a frame.
        if self.surface().is_some_and(native::held_in_corner) {
            return;
        }
        let now = self.surface().and_then(native::parent_client).map_or((size.width, size.height), |(w, h)| (w as u32, h as u32));
        if !fills && now != (w, h) && now.0 > 0 && now.1 > 0 {
            if let Some(moved) = keep_to_corner(r, (w, h), now) {
                if let Err(e) = self.set_bounds(app, Some(moved)) {
                    tracing::debug!("follow resize: {e}");
                }
            }
            return;
        }
        if !fills || (w, h) == (size.width, size.height) || size.width == 0 || size.height == 0 {
            return;
        }
        let full = SurfaceRect { x: 0.0, y: 0.0, width: f64::from(size.width), height: f64::from(size.height) };
        if let Err(e) = self.set_bounds(app, Some(full)) {
            tracing::debug!("follow resize: {e}");
        }
    }

    /// `r`, which the page measured when its window was `viewport` (physical
    /// px), for the window as it is now. A page busy laying out a large
    /// library reports places measured at an older size while the window is
    /// resized; the corner player then stays in the corner instead of
    /// jumping back to where that size had it.
    pub fn measured_at(&self, r: SurfaceRect, viewport: Option<(f64, f64)>) -> SurfaceRect {
        let (Some((vw, vh)), Some(now)) = (viewport, self.surface().and_then(native::parent_client)) else { return r };
        let stale = (vw - f64::from(now.0)).abs() > 2.0 || (vh - f64::from(now.1)).abs() > 2.0;
        if !stale || vw < 1.0 || vh < 1.0 {
            return r;
        }
        keep_to_corner(r, (vw.round() as u32, vh.round() as u32), (now.0 as u32, now.1 as u32)).unwrap_or(r)
    }

    /// Re-aligns the overlay after the main window moves.
    pub fn reposition_overlay<R: Runtime>(&self, app: &AppHandle<R>) {
        if self.in_pip() {
            return;
        }
        let rect = *self.last_rect.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if rect.is_some() {
            if let Err(e) = self.place_overlay(app, rect) {
                tracing::warn!("overlay reposition failed: {e}");
            }
        }
    }

    /// Engine state with the manager's view on top: phase, capabilities,
    /// session settings.
    pub fn decorate(&self, mut s: PlayerState) -> PlayerState {
        let (step, live, resolve_ms, title) = {
            let f = self.flow();
            (f.step, f.live, f.resolve_ms, f.title.clone())
        };
        s.live = live;
        s.title = title;
        s.resolve_ms = resolve_ms;
        s.phase = match step {
            Step::Resolving => control::Phase::Resolving,
            Step::Failed => control::Phase::Failed,
            _ if self.supervisor.is_recovering() => control::Phase::Recovering,
            Step::Idle if !s.opening => control::Phase::Idle,
            _ => control::engine_phase(control::EngineFacts {
                opening: s.opening,
                idle: s.idle,
                restarted: s.restarted,
                seeking: s.seeking,
                eof: s.eof,
                paused_for_cache: s.paused_for_cache,
                paused: s.paused,
                live,
            }),
        };
        let count = |k: control::TrackKind| s.tracks.iter().filter(|t| t.kind == k).count();
        let playing = matches!(step, Step::Engine) && !s.idle;
        s.capabilities = Capabilities {
            seek: playing && s.seekable && !live && s.duration.is_some_and(|d| d > 0.0),
            speed: playing && s.seekable && !live,
            audio_tracks: playing && count(control::TrackKind::Audio) >= 2,
            subtitles: playing && count(control::TrackKind::Sub) >= 1,
            video: playing && (s.video_width.is_some() || count(control::TrackKind::Video) >= 1),
            tone_mapping: playing && control::is_hdr(s.gamma.as_deref()),
        };
        s.picture = self.prefs();
        if s.deinterlacing && s.picture.deinterlace == control::DeinterlaceMode::Auto {
            s.interlaced = Some(true);
        }
        s
    }

    pub(super) fn raw_state(&self) -> PlayerState {
        self.lock().as_ref().map(|s| s.engine.state()).unwrap_or_default()
    }

    pub fn state(&self) -> PlayerState {
        self.decorate(self.raw_state())
    }

    /// Sends the current state to the UI (for changes the engine does not report).
    pub(super) fn publish(&self) {
        let emit = self.emit.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        if let Some(emit) = emit {
            emit(&self.state());
        }
    }

    /// Starts a play request: cancels the previous one's work and shows
    /// "Resolving" until [`Self::play`] hands the stream to the engine.
    pub fn begin_request(&self) -> Ticket {
        // Before the token changes hands: a recovery of the old stream must
        // not run on (and take connections with) the new request's token.
        self.supervisor.clear();
        let seq = self.seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let cancel = tokio_util::sync::CancellationToken::new();
        let previous = std::mem::replace(&mut *self.cancel.lock().unwrap_or_else(std::sync::PoisonError::into_inner), cancel.clone());
        previous.cancel();
        {
            let mut f = self.flow();
            f.step = Step::Resolving;
            f.resolve_ms = None;
        }
        self.publish();
        Ticket { seq, cancel, started: std::time::Instant::now() }
    }

    pub fn is_latest(&self, ticket: &Ticket) -> bool {
        self.seq.load(std::sync::atomic::Ordering::SeqCst) == ticket.seq
    }

    /// Resolving failed: show it, unless a newer request took over.
    pub fn fail_request(&self, ticket: &Ticket) {
        if self.is_latest(ticket) {
            self.flow().step = Step::Failed;
            self.supervisor.clear();
            self.publish();
        }
    }

    pub(super) fn buffer_plan(&self, req: &request::StreamRequest) -> control::BufferPlan {
        control::buffer_plan(self.prefs().buffer_profile, req.live, req.looks_hls())
    }

    pub fn load(&self, source: &str) -> AppResult<()> {
        self.supervisor.clear();
        self.with_engine(|e| e.load(source))?;
        {
            let mut f = self.flow();
            f.step = Step::Engine;
            f.live = false;
        }
        self.publish();
        Ok(())
    }

    /// Plays a resolved stream under supervision (diagnosis + bounded
    /// recovery + failover to `fallbacks`). Refuses a ticket that is no
    /// longer the latest, so an old request can never replace a newer one.
    pub fn play(
        &self,
        ticket: &Ticket,
        req: request::StreamRequest,
        fallbacks: Vec<crate::catalog::query::PlayableRef>,
        start: Option<f64>,
    ) -> AppResult<()> {
        let plan = self.buffer_plan(&req);
        let prefs = self.prefs();
        self.with_engine(|e| {
            // Checked under the session lock: two requests cannot both pass.
            if !self.is_latest(ticket) || ticket.cancel.is_cancelled() {
                return Err(AppError::Cancelled);
            }
            let state = e.state();
            let url = req.url.clone();
            self.supervisor.begin(req.clone(), fallbacks, &state, prefs.hardware_decoding, machine::Limits::from_plan(&plan));
            tracing::info!(title = %req.title, live = req.live, profile = ?plan.effective, "play");
            // Live streams have no position to resume.
            let start = start.filter(|s| !req.live && *s > 0.0);
            e.load_with(&req, &url, &LoadOptions { properties: plan.properties(), start, ..LoadOptions::default() })
        })?;
        {
            let mut f = self.flow();
            f.step = Step::Engine;
            f.live = req.live;
            f.title = Some(req.title.clone());
            f.resolve_ms = Some(ms(ticket.started.elapsed()));
        }
        self.prefs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).effective_buffer = plan.effective;
        self.publish();
        Ok(())
    }

    /// Stops the current stream so its connection closes before the request
    /// opens another one; the player keeps showing "Resolving". Without an
    /// engine (nothing has played yet) there is nothing to stop.
    pub async fn halt(&self, ticket: &Ticket) -> AppResult<()> {
        self.close_stream(|| self.is_latest(ticket) && !ticket.cancel.is_cancelled()).await
    }

    /// Stops the engine's stream and waits for its connection to close.
    /// `Cancelled` once `current` says the caller was replaced: the stream is
    /// then no longer theirs to stop.
    pub(super) async fn close_stream(&self, current: impl Fn() -> bool) -> AppResult<()> {
        {
            let session = self.lock();
            // Checked under the session lock, as in [`Self::play`].
            if !current() {
                return Err(AppError::Cancelled);
            }
            if let Some(s) = session.as_ref() {
                s.engine.execute(&PlayerCommand::Stop)?;
            }
        }
        // mpv closes the stream after the command returns; `path` goes once
        // it has. Bounded: a stuck connection must not block the caller.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while self.engine_property("path").is_some() && std::time::Instant::now() < end {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            if !current() {
                return Err(AppError::Cancelled);
            }
        }
        Ok(())
    }

    /// The app's page is loading anew (a reload, or the web view recovering
    /// from a crash): the page that placed the picture and its controls is
    /// gone, and the new one knows nothing of them. Left alone they stay where
    /// they were, no longer following the window, so playback stops and they
    /// leave the screen with it.
    pub async fn page_reloaded<R: Runtime>(&self, app: &AppHandle<R>) {
        let _ = self.stop();
        if self.in_pip() {
            if let Err(e) = self.set_pip(app, false, false).await {
                tracing::debug!("page reload, picture-in-picture: {e}");
            }
        }
        let _ = self.set_filling(app, false, false);
        let _ = self.set_docks(app, Vec::new(), 0.0);
        self.set_round(0.0);
        if let Err(e) = self.place(app, None) {
            tracing::debug!("page reload, hiding the picture: {e}");
        }
        // Without an engine there is no picture to hide, but the controls may still show.
        if let Err(e) = self.place_overlay(app, None) {
            tracing::debug!("page reload, hiding the controls: {e}");
        }
        *self.last_rect.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        if let Some(main) = app.get_webview_window(MAIN_LABEL) {
            if main.is_fullscreen().unwrap_or(false) {
                #[cfg(desktop)]
                let _ = main.set_fullscreen(false);
                #[cfg(mobile)]
                let _ = main;
            }
        }
    }

    /// Adds the subtitle file at `path` to what plays and shows it.
    pub fn add_subtitle(&self, path: &std::path::Path, title: &str) -> AppResult<()> {
        let path = path.to_str().ok_or_else(|| AppError::Internal("subtitle path is not text".into()))?;
        let r = self.with_engine(|e| e.add_subtitle(path, title));
        self.publish();
        r
    }

    /// Stops playback and drops any request still resolving.
    pub fn stop(&self) -> AppResult<()> {
        self.seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.cancel.lock().unwrap_or_else(std::sync::PoisonError::into_inner).cancel();
        self.supervisor.clear();
        {
            let mut f = self.flow();
            f.step = Step::Idle;
            f.title = None;
        }
        let r = self.with_engine(|e| e.execute(&PlayerCommand::Stop));
        self.publish();
        r
    }

    /// The stream playing now, and the form of its address in use.
    pub fn current_stream(&self) -> Option<(request::StreamRequest, String)> {
        self.supervisor.current_request()
    }

    /// Runs the network diagnosis for what is playing (or last failed).
    pub async fn diagnose(&self, client: &reqwest::Client) -> AppResult<probe::Diagnosis> {
        let (req, url) = self.supervisor.current_request().ok_or_else(|| AppError::InvalidInput("nothing is playing".into()))?;
        let probe_req = request::StreamRequest { url, ..req };
        Ok(probe::diagnose(client, &probe_req, &tokio_util::sync::CancellationToken::new()).await)
    }

    /// Runs a control command, refusing what the current stream does not support.
    pub fn execute(&self, cmd: &PlayerCommand) -> AppResult<()> {
        let caps = self.state().capabilities;
        let unsupported = |what: &str| Err(AppError::InvalidInput(format!("{what} is not available for this stream")));
        match cmd {
            PlayerCommand::Stop => return self.stop(),
            PlayerCommand::Seek { .. } | PlayerCommand::SeekRelative { .. } if !caps.seek => return unsupported("Seeking"),
            PlayerCommand::SetSpeed { .. } if !caps.speed => return unsupported("Playback speed"),
            PlayerCommand::SelectAudio { id: Some(id) } | PlayerCommand::SelectSubtitle { id: Some(id) } => {
                let kind = if matches!(cmd, PlayerCommand::SelectAudio { .. }) { control::TrackKind::Audio } else { control::TrackKind::Sub };
                if !self.raw_state().tracks.iter().any(|t| t.kind == kind && t.id == *id) {
                    return Err(AppError::InvalidInput("no such track".into()));
                }
            }
            _ => {}
        }
        self.with_engine(|e| e.execute(cmd))?;
        {
            let mut p = self.prefs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match *cmd {
                PlayerCommand::SetAspect { aspect } => p.aspect = aspect,
                PlayerCommand::SetDeinterlace { mode } => p.deinterlace = mode,
                PlayerCommand::SetToneMapping { mode, dynamic_peak } => {
                    p.tone_mapping = mode;
                    p.dynamic_peak = dynamic_peak;
                }
                PlayerCommand::SetSubtitleStyle { style } => p.subtitle_style = style,
                PlayerCommand::SetBufferProfile { profile } => p.buffer_profile = profile,
                PlayerCommand::SetHardwareDecoding { enabled } => p.hardware_decoding = enabled,
                _ => {}
            }
        }
        if matches!(cmd, PlayerCommand::SetSubtitleStyle { .. }) {
            self.place_subtitles();
        }
        if cmd.is_preference() || matches!(cmd, PlayerCommand::SetAspect { .. }) {
            self.publish();
        }
        Ok(())
    }

    /// Settings changed elsewhere (the Settings page): apply them to a running player.
    pub fn update_preferences(&self, prefs: PictureSettings, languages: &control::Languages) {
        let changed = {
            let mut p = self.prefs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let next = PictureSettings { aspect: p.aspect, effective_buffer: p.effective_buffer, ..prefs };
            let changed = *p != next;
            *p = next;
            changed
        };
        let p = self.prefs();
        let applied = self.with_engine(|e| {
            e.apply(&session_properties(&p, languages))?;
            e.execute(&PlayerCommand::SetHardwareDecoding { enabled: p.hardware_decoding })
        });
        if let Err(e) = applied {
            if !matches!(e, AppError::Playback(ref m) if m.contains("not attached")) {
                tracing::warn!("player settings not applied: {e}");
            }
        }
        self.place_subtitles();
        if changed {
            self.publish();
        }
    }

    /// Uses `engine` without a window (no surface, no overlay, no watchdog
    /// task): for tools and tests that drive the manager directly. `sink`
    /// receives every state the manager publishes.
    #[doc(hidden)]
    pub fn attach_engine(&self, engine: Box<dyn PlaybackEngine>, prefs: PictureSettings, sink: StateSink) -> AppResult<()> {
        let mut guard = self.lock();
        if guard.is_some() {
            return Err(AppError::InvalidInput("already attached".into()));
        }
        *self.prefs.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = prefs;
        engine.apply(&session_properties(&prefs, &control::Languages::default()))?;
        *guard = Some(Session {
            engine,
            surface: None,
            watch: tokio_util::sync::CancellationToken::new(),
        });
        drop(guard);
        self.place_subtitles();
        *self.emit.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sink);
        Ok(())
    }

    #[doc(hidden)]
    pub fn engine_property(&self, name: &str) -> Option<String> {
        self.with_engine(|e| Ok(e.property(name))).ok().flatten()
    }

    #[doc(hidden)]
    pub fn engine_command(&self, args: &[&str]) -> AppResult<()> {
        self.with_engine(|e| e.raw_command(args))
    }

    /// Engine state without the manager's view (what the supervisor sees).
    #[doc(hidden)]
    pub fn engine_state(&self) -> PlayerState {
        self.raw_state()
    }

    /// Stops the engine and destroys the surface. Call on the main thread
    /// (window events are delivered there). Safe to call repeatedly.
    pub fn shutdown(&self) {
        let session = self.lock().take();
        if let Some(s) = session {
            s.watch.cancel();
            drop(s.engine);
            if let Some(surface) = s.surface {
                surface.destroy();
            }
            native::pip_destroy();
            self.pip.store(false, std::sync::atomic::Ordering::SeqCst);
            for b in self.backdrops.lock().unwrap_or_else(std::sync::PoisonError::into_inner).drain(..) {
                b.destroy();
            }
            tracing::info!("player shut down");
        }
        *self.emit.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

#[cfg(test)]
mod corner_tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> SurfaceRect {
        SurfaceRect { x, y, width, height }
    }

    #[test]
    fn a_picture_in_the_corner_is_held_by_its_distance_from_it() {
        assert_eq!(corner_gaps(rect(776.0, 511.0, 400.0, 225.0), (1200, 760)), Some((24, 24)));
        assert_eq!(corner_gaps(rect(292.0, 89.0, 453.0, 255.0), (1200, 760)), None, "a picture in its page");
        assert_eq!(corner_gaps(rect(0.0, 0.0, 1200.0, 760.0), (1200, 760)), None, "one filling the window");
    }

    #[test]
    fn the_corner_player_keeps_to_the_bottom_right_as_the_window_changes_size() {
        // 400×225 at 24 px from the right and bottom of a 1200×760 window.
        let mini = rect(776.0, 511.0, 400.0, 225.0);
        assert_eq!(keep_to_corner(mini, (1200, 760), (1500, 960)), Some(rect(1076.0, 711.0, 400.0, 225.0)));
        assert_eq!(keep_to_corner(mini, (1200, 760), (900, 600)), Some(rect(476.0, 351.0, 400.0, 225.0)));
        // A picture in its place in a page (top left, or wide) is the page's to move.
        assert_eq!(keep_to_corner(rect(292.0, 89.0, 453.0, 255.0), (1200, 760), (1500, 960)), None);
        assert_eq!(keep_to_corner(rect(10.0, 10.0, 1170.0, 720.0), (1200, 760), (1500, 960)), None);
    }
}
