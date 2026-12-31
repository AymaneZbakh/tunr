//! Native Win32 window that the playback engine renders into.
//!
//! In the app it is a child of the Tauri window placed ABOVE the WebView2
//! child. (Measured: a transparent WebView2 does not reveal sibling child
//! windows below it — it shows the desktop or the parent background — so UI
//! over video is drawn by a separate transparent overlay window instead.)
//! Create and destroy on the thread that owns the parent window; moving and
//! hiding are posted asynchronously and are safe from any thread.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, CreateRoundRectRgn, GetStockObject, SetWindowRgn, BLACK_BRUSH, HBRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetParent, GetWindow, GetWindowRect, IsWindowVisible, LoadCursorW, PostMessageW,
    RegisterClassExW, SetWindowPos, ShowWindow, ShowWindowAsync, GW_CHILD, GW_HWNDNEXT, HWND_TOP, IDC_ARROW, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, WM_APP, WM_SIZE, WM_WINDOWPOSCHANGED, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use super::SurfaceRect;
use crate::error::{AppError, AppResult};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Posted to a surface when its corner radius changes.
const WM_ROUND: u32 = WM_APP + 1;
/// The surface with rounded corners (the mini player), and their radius.
static ROUND: Mutex<(isize, i32)> = Mutex::new((0, 0));

/// Rounds the picture's corners by `radius` physical pixels (0: square).
pub fn set_round(surface: isize, radius: i32) {
    {
        let mut r = ROUND.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if *r == (surface, radius) {
            return;
        }
        *r = (surface, radius);
    }
    // SAFETY: a posted message to our own window; harmless if it is gone.
    unsafe { PostMessageW(surface as HWND, WM_ROUND, 0, 0) };
}

unsafe fn round_corners(hwnd: HWND) {
    let (surface, radius) = *ROUND.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if surface != hwnd as isize {
        return;
    }
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    GetClientRect(hwnd, &mut rc);
    // The window owns the region once set.
    let region = if radius > 0 { CreateRoundRectRgn(0, 0, rc.right + 1, rc.bottom + 1, radius * 2, radius * 2) } else { std::ptr::null_mut() };
    SetWindowRgn(hwnd, region, 1);
}

/// x, y, width, height.
pub(super) type Box4 = [f64; 4];

/// The picture on its way to a new place (full screen, filling the window,
/// the mini player): moved a step per screen refresh instead of jumping.
struct Ease {
    surface: isize,
    /// Where it started, on screen: the window itself may grow meanwhile.
    from: Box4,
    /// Where it is now, on screen.
    now: Box4,
    /// Where it goes, in the parent's client area. None: not told yet
    /// (filling the window, the client area itself is the target).
    to: Option<Box4>,
    start: Instant,
    /// The parent's client size last seen while filling.
    client: (i32, i32),
}

static EASE: Mutex<Option<Ease>> = Mutex::new(None);
pub(super) const EASE_TIME: Duration = Duration::from_millis(280);
/// How long it waits to be told where to go.
const EASE_WAIT: Duration = Duration::from_millis(500);

/// Progress along the way, for `t` in 0..1: quick to leave, soft to arrive.
fn eased(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub(super) fn between(a: Box4, b: Box4, t: f64) -> Box4 {
    let k = eased(t);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
}

fn easing() -> std::sync::MutexGuard<'static, Option<Ease>> {
    EASE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) unsafe fn screen_box(hwnd: HWND) -> Option<Box4> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    (GetWindowRect(hwnd, &mut r) != 0).then(|| [f64::from(r.left), f64::from(r.top), f64::from(r.right - r.left), f64::from(r.bottom - r.top)])
}

/// One step. None when it has arrived (or gave up waiting).
unsafe fn ease_step(e: &mut Ease) -> Option<Box4> {
    let surface = e.surface as HWND;
    let parent = GetParent(surface);
    let mut origin = POINT { x: 0, y: 0 };
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if ClientToScreen(parent, &mut origin) == 0 || GetClientRect(parent, &mut rc) == 0 {
        return None;
    }
    let target = if FILL_SURFACE.load(Ordering::SeqCst) == e.surface {
        Some([0.0, 0.0, f64::from(rc.right), f64::from(rc.bottom)])
    } else {
        e.to
    };
    let (ox, oy) = (f64::from(origin.x), f64::from(origin.y));
    let spent = e.start.elapsed();
    let Some(t) = target else {
        return (spent < EASE_WAIT).then(|| [e.now[0] - ox, e.now[1] - oy, e.now[2], e.now[3]]);
    };
    let k = spent.as_secs_f64() / EASE_TIME.as_secs_f64();
    if k >= 1.0 {
        return None;
    }
    e.now = between(e.from, [t[0] + ox, t[1] + oy, t[2], t[3]], k);
    Some([e.now[0] - ox, e.now[1] - oy, e.now[2], e.now[3]])
}

pub(super) unsafe fn put(surface: isize, b: Box4, flags: u32) {
    let (x, y) = (b[0].round(), b[1].round());
    // The far edges are rounded too, so they don't shiver.
    let (r, d) = ((b[0] + b[2]).round(), (b[1] + b[3]).round());
    SetWindowPos(surface as HWND, std::ptr::null_mut(), x as i32, y as i32, (r - x).max(1.0) as i32, (d - y).max(1.0) as i32, flags);
}

/// The next move of `surface` is eased rather than a jump: from where it is
/// now to the next place it is given (or the whole window, when filling).
/// Nothing while it is hidden.
pub fn ease(surface: isize) {
    // SAFETY: reads a window of ours.
    let Some(from) = (unsafe { (IsWindowVisible(surface as HWND) != 0).then(|| screen_box(surface as HWND)).flatten() }) else { return };
    let running = {
        let mut e = easing();
        let running = e.as_ref().is_some_and(|e| e.surface == surface);
        *e = Some(Ease { surface, from, now: from, to: None, start: Instant::now(), client: (0, 0) });
        running
    };
    if !running {
        run_ease(surface);
    }
}

/// Stops an ease where it is (the picture moves to another window).
pub fn cancel_ease(surface: isize) {
    let _ = easing().take_if(|e| e.surface == surface);
}

fn run_ease(surface: isize) {
    let _ = std::thread::Builder::new().name("player-ease".into()).spawn(move || loop {
        // SAFETY: waits for the next screen refresh; moves our window with async calls.
        unsafe {
            if DwmFlush() != 0 {
                std::thread::sleep(Duration::from_millis(8));
            }
            let mut guard = easing();
            let Some(e) = guard.as_mut().filter(|e| e.surface == surface) else { return };
            let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS;
            match ease_step(e) {
                Some(b) => put(surface, b, flags),
                None => {
                    let fill = FILL_SURFACE.load(Ordering::SeqCst) == surface;
                    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                    if fill && GetClientRect(GetParent(surface as HWND), &mut rc) != 0 {
                        put(surface, [0.0, 0.0, f64::from(rc.right), f64::from(rc.bottom)], flags);
                    } else if let Some(to) = e.to {
                        put(surface, to, flags);
                    }
                    *guard = None;
                    return;
                }
            }
        }
    });
}

/// Where the picture goes when its window (which it fills) just changed
/// size: None to fill it at once, as usual.
unsafe fn ease_on_resize(surface: isize, client: (i32, i32)) -> Option<Box4> {
    let mut guard = easing();
    let e = guard.as_mut().filter(|e| e.surface == surface)?;
    if e.client != client {
        // It grew (full screen) on the way: from here, towards the new size.
        if e.client != (0, 0) {
            e.from = e.now;
            e.start = Instant::now();
        }
        e.client = client;
    }
    ease_step(e)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_SIZE {
        // The engine renders into its own child window and would otherwise
        // notice the new size a little later (a frame of the old picture
        // size, or of black, on every resize). Resize it now.
        let (w, h) = ((lparam & 0xffff) as i32, ((lparam >> 16) & 0xffff) as i32);
        let mut child = GetWindow(hwnd, GW_CHILD);
        while !child.is_null() {
            SetWindowPos(child, std::ptr::null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
            child = GetWindow(child, GW_HWNDNEXT);
        }
    }
    if msg == WM_SIZE || msg == WM_ROUND {
        round_corners(hwnd);
    }
    if msg == WM_CORNER {
        place_corner(GetParent(hwnd));
        return 0;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Posted to a surface to put it in its corner (see `CORNER`).
const WM_CORNER: u32 = WM_APP + 2;

/// A picture held in its parent's bottom-right corner (the corner player):
/// the surface, the overlay window kept over it (0: none), its distance from
/// that corner and its size, in physical pixels. Its position is worked out
/// from the parent's size at the moment it is applied, inside the parent's own
/// size change: a position computed for an older size, posted and applied
/// late while the window is being resized, made the picture shake.
#[derive(Debug, Clone, Copy)]
struct Corner {
    surface: isize,
    overlay: isize,
    right: i32,
    bottom: i32,
    width: i32,
    height: i32,
}

static CORNER: Mutex<Option<Corner>> = Mutex::new(None);

fn corner() -> std::sync::MutexGuard<'static, Option<Corner>> {
    CORNER.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The picture is no longer held in a corner (moved elsewhere, filling, in a window of its own).
pub fn clear_corner() {
    *corner() = None;
}

/// Whether `surface` is held in its parent's corner (it then follows the
/// parent's size by itself).
pub fn held_in_corner(surface: isize) -> bool {
    corner().is_some_and(|c| c.surface == surface)
}

/// Whether `surface` is gliding to a new place.
pub fn easing_now(surface: isize) -> bool {
    easing().as_ref().is_some_and(|e| e.surface == surface)
}

/// Puts the corner picture (and its controls) in `parent`'s corner, as
/// `parent` is now. Runs on `parent`'s thread.
unsafe fn place_corner(parent: HWND) {
    let Some(c) = *corner() else { return };
    if FILL_SURFACE.load(Ordering::SeqCst) == c.surface || GetParent(c.surface as HWND) != parent {
        return;
    }
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if GetClientRect(parent, &mut rc) == 0 || rc.right <= 0 || rc.bottom <= 0 {
        return;
    }
    let (x, y) = (rc.right - c.right - c.width, rc.bottom - c.bottom - c.height);
    SetWindowPos(c.surface as HWND, std::ptr::null_mut(), x, y, c.width, c.height, SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW);
    let mut origin = POINT { x: 0, y: 0 };
    if c.overlay != 0 && IsWindowVisible(c.overlay as HWND) != 0 && ClientToScreen(parent, &mut origin) != 0 {
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
        SetWindowPos(c.overlay as HWND, std::ptr::null_mut(), origin.x + x, origin.y + y, c.width, c.height, flags);
    }
}

/// The size of `surface`'s parent's client area now, from the window itself
/// (the windowing library's own record of it can lag behind a resize).
pub fn parent_client(surface: isize) -> Option<(i32, i32)> {
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: reads windows of ours; a gone window just fails.
    let ok = unsafe { GetClientRect(GetParent(surface as HWND), &mut rc) != 0 };
    (ok && rc.right > 0 && rc.bottom > 0).then_some((rc.right, rc.bottom))
}

/// While the player fills the window: the surface to keep at the parent's
/// client size, and the overlay window to keep over it (0 = none).
static FILL_SURFACE: AtomicIsize = AtomicIsize::new(0);
static FILL_OVERLAY: AtomicIsize = AtomicIsize::new(0);
static FILL_BACKDROPS: [AtomicIsize; 4] = [const { AtomicIsize::new(0) }; 4];

/// Makes `surface` (and `overlay`) follow the parent window's client area
/// from inside the parent's own size change (`None` stops). Going full
/// screen, the picture then has the new size in the same step as the window,
/// instead of showing at the old size in a corner for a couple of frames
/// while the change travels through the event loop (measured: ~30 ms).
/// The controls' blurred `backdrops` hide when the overlay changes size, until
/// the overlay page has drawn its controls at the new size and reported them.
pub fn fill_parent(surface: Option<isize>, overlay: Option<isize>, backdrops: [Option<isize>; 4]) {
    for (slot, b) in FILL_BACKDROPS.iter().zip(backdrops) {
        slot.store(b.unwrap_or(0), Ordering::SeqCst);
    }
    FILL_OVERLAY.store(overlay.unwrap_or(0), Ordering::SeqCst);
    FILL_SURFACE.store(surface.unwrap_or(0), Ordering::SeqCst);
}

/// The parent window's handler, ahead of the windowing library's own.
unsafe extern "system" fn parent_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    let surface = FILL_SURFACE.load(Ordering::SeqCst);
    if msg == WM_WINDOWPOSCHANGED {
        // The corner player keeps to its corner in the same step as the window.
        if surface == 0 {
            place_corner(hwnd);
        }
    }
    if msg == WM_WINDOWPOSCHANGED && surface != 0 {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if GetClientRect(hwnd, &mut rc) != 0 && rc.right > 0 && rc.bottom > 0 {
            // Same thread as the surface: applied now, before this message
            // returns (the engine's own window follows from WM_SIZE below).
            match ease_on_resize(surface, (rc.right, rc.bottom)) {
                Some(b) => put(surface, b, SWP_NOACTIVATE | SWP_NOZORDER),
                None => {
                    SetWindowPos(surface as HWND, std::ptr::null_mut(), 0, 0, rc.right, rc.bottom, SWP_NOACTIVATE | SWP_NOZORDER);
                }
            }
            let overlay = FILL_OVERLAY.load(Ordering::SeqCst);
            let mut origin = POINT { x: 0, y: 0 };
            if overlay != 0 && ClientToScreen(hwnd, &mut origin) != 0 {
                let mut was = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                if GetWindowRect(overlay as HWND, &mut was) != 0 && (was.right - was.left, was.bottom - was.top) != (rc.right, rc.bottom) {
                    for slot in &FILL_BACKDROPS {
                        let backdrop = slot.load(Ordering::SeqCst);
                        if backdrop != 0 {
                            ShowWindow(backdrop as HWND, SW_HIDE);
                        }
                    }
                }
                let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
                SetWindowPos(overlay as HWND, std::ptr::null_mut(), origin.x, origin.y, rc.right, rc.bottom, flags);
            }
        }
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

static CLASS: OnceLock<Vec<u16>> = OnceLock::new();

fn class_name() -> AppResult<&'static [u16]> {
    let name = CLASS.get_or_init(|| {
        let name = wide("TunrVideoSurface");
        // SAFETY: all pointers are valid for the call; registering twice just fails harmlessly.
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                // No full redraw on resize: the engine's picture stays up
                // (stretched for a frame) instead of being wiped to black.
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: GetModuleHandleW(std::ptr::null()),
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH,
                lpszMenuName: std::ptr::null(),
                lpszClassName: name.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            RegisterClassExW(&wc);
        }
        name
    });
    Ok(name.as_slice())
}

pub struct VideoSurface {
    hwnd: isize,
}

impl VideoSurface {
    /// Child surface inside `parent` (hidden until bounds are set).
    pub fn create_child(parent: isize) -> AppResult<Self> {
        Self::create(Some(parent), "", 0, 0)
    }

    /// Stand-alone top-level window (used by the playback smoke test).
    pub fn create_toplevel(title: &str, width: i32, height: i32) -> AppResult<Self> {
        Self::create(None, title, width, height)
    }

    fn create(parent: Option<isize>, title: &str, width: i32, height: i32) -> AppResult<Self> {
        let class = class_name()?;
        let title = wide(title);
        let (style, parent_hwnd, w, h) = match parent {
            Some(p) => (WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN, p as HWND, 1, 1),
            None => (WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN, std::ptr::null_mut(), width, height),
        };
        // SAFETY: class is registered; all pointers valid for the call.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                100,
                100,
                w,
                h,
                parent_hwnd,
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(AppError::Playback(format!("CreateWindowExW failed: {}", std::io::Error::last_os_error())));
        }
        if let Some(p) = parent {
            // SAFETY: called on the parent's thread (see the module notes); installing it again is a no-op update.
            unsafe { SetWindowSubclass(p as HWND, Some(parent_proc), 1, 0) };
        }
        Ok(Self { hwnd: hwnd as isize })
    }

    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    /// Moves/resizes the surface (physical pixels, relative to the parent's
    /// client area) and shows it, or hides it for `None`.
    pub fn set_bounds(&self, rect: Option<SurfaceRect>) {
        let hwnd = self.hwnd as HWND;
        if corner().is_some_and(|c| c.surface == self.hwnd) {
            clear_corner();
        }
        {
            let mut guard = easing();
            if let Some(e) = guard.as_mut().filter(|e| e.surface == self.hwnd) {
                match rect {
                    // On its way: it goes there instead, from where it is.
                    Some(r) => {
                        let to = [r.x, r.y, r.width, r.height];
                        if e.to.is_none() && FILL_SURFACE.load(Ordering::SeqCst) != self.hwnd {
                            e.start = Instant::now();
                        }
                        e.to = Some(to);
                        return;
                    }
                    None => *guard = None,
                }
            }
        }
        // SAFETY: hwnd is a window we created; async flags make this safe cross-thread.
        unsafe {
            match rect {
                Some(r) => {
                    SetWindowPos(
                        hwnd,
                        HWND_TOP,
                        r.x.round() as i32,
                        r.y.round() as i32,
                        r.width.round().max(1.0) as i32,
                        r.height.round().max(1.0) as i32,
                        SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS | SWP_SHOWWINDOW,
                    );
                }
                None => {
                    ShowWindowAsync(hwnd, SW_HIDE);
                }
            }
        }
    }

    /// Holds the surface `right` and `bottom` pixels from its parent's
    /// bottom-right corner, `width` × `height`, with `overlay` over it, and
    /// shows it there (see `Corner`).
    pub fn set_corner(&self, right: i32, bottom: i32, width: i32, height: i32, overlay: Option<isize>) {
        *corner() = Some(Corner { surface: self.hwnd, overlay: overlay.unwrap_or(0), right, bottom, width: width.max(1), height: height.max(1) });
        // SAFETY: a posted message to our own window; harmless if it is gone.
        unsafe { PostMessageW(self.hwnd as HWND, WM_CORNER, 0, 0) };
    }

    /// Must run on the thread that created the window.
    pub fn destroy(self) {
        let _ = easing().take_if(|e| e.surface == self.hwnd);
        let _ = FILL_SURFACE.compare_exchange(self.hwnd, 0, Ordering::SeqCst, Ordering::SeqCst);
        if corner().is_some_and(|c| c.surface == self.hwnd) {
            clear_corner();
        }
        // SAFETY: we own the window; caller guarantees the creating thread.
        unsafe { DestroyWindow(self.hwnd as HWND) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eases_from_one_box_to_another() {
        let (a, b) = ([0.0, 0.0, 100.0, 100.0], [10.0, 20.0, 200.0, 300.0]);
        assert_eq!(between(a, b, 0.0), a);
        assert_eq!(between(a, b, 1.0), b);
        let half = between(a, b, 0.5);
        assert!(half[2] > 150.0 && half[2] < 200.0, "past the middle at half time: {half:?}");
    }
}
