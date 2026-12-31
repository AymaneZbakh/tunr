//! Picture-in-picture: a small always-on-top window of its own that the video
//! moves into, so it stays in view over other programs (and while the main
//! window is minimized). The player's overlay window follows it there and
//! draws the controls, as it does over the main window.
//!
//! Everything here runs on the thread that owns the windows (the main one).

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmFlush, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, GetStockObject, MonitorFromRect, MonitorFromWindow, BLACK_BRUSH, HBRUSH, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, GetSystemMetrics, GetWindowRect, IsWindow, IsWindowVisible,
    KillTimer, RegisterClassExW, SetParent, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWLP_HWNDPARENT, HTCAPTION, HTCLIENT,
    HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, MINMAXINFO, SM_SWAPBUTTON, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, WMSZ_BOTTOM, WMSZ_BOTTOMLEFT, WMSZ_BOTTOMRIGHT, WMSZ_LEFT, WMSZ_RIGHT, WMSZ_TOP,
    WMSZ_TOPLEFT, WMSZ_TOPRIGHT, WM_CLOSE, WM_GETMINMAXINFO, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_SIZING, WM_TIMER,
    WM_WINDOWPOSCHANGED, WNDCLASSEXW, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
};

use crate::error::{AppError, AppResult};

/// The window, and what is in it while it shows (0 = none).
static PIP: AtomicIsize = AtomicIsize::new(0);
static SURFACE: AtomicIsize = AtomicIsize::new(0);
static OVERLAY: AtomicIsize = AtomicIsize::new(0);
/// Where the user left it, for the next time (this session).
static LAST: Mutex<Option<(i32, i32, i32, i32)>> = Mutex::new(None);

/// Size the first time, and the smallest it can get (at 100 % scaling).
const START: (i32, i32) = (480, 270);
const MIN: (i32, i32) = (288, 162);
const MARGIN: i32 = 24;

/// Checks that the controls are still over the picture.
const TEND_TIMER: usize = 1;
const TEND_MS: u32 = 400;

/// What brings the video back into the app.
static LEAVE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Sets what closing the window (or double-clicking it) does.
pub fn pip_on_leave(leave: Box<dyn Fn() + Send + Sync>) {
    let _ = LEAVE.set(leave);
}

fn leave() {
    if let Some(f) = LEAVE.get() {
        f();
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn scaled(hwnd: HWND, v: i32) -> i32 {
    // SAFETY: reads the window's DPI; 0 for an invalid handle.
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
    v * dpi / 96
}

/// Keeps a window being resized at 16:9, moving the edge the user is not holding.
pub(super) fn keep_shape(edge: u32, r: &mut (i32, i32, i32, i32)) {
    let (w, h) = (r.2 - r.0, r.3 - r.1);
    match edge {
        WMSZ_TOP | WMSZ_BOTTOM => r.2 = r.0 + h * 16 / 9,
        WMSZ_LEFT | WMSZ_RIGHT => r.3 = r.1 + w * 9 / 16,
        WMSZ_TOPLEFT | WMSZ_TOPRIGHT => r.1 = r.3 - w * 9 / 16,
        _ => r.3 = r.1 + w * 9 / 16,
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // No visible frame: the whole window is picture.
        WM_NCCALCSIZE if wparam != 0 => 0,
        // Never a dead end, even without the controls: closing it or
        // double-clicking it goes back to the app, and dragging moves it.
        WM_CLOSE | WM_NCLBUTTONDBLCLK => {
            leave();
            0
        }
        WM_NCHITTEST => match DefWindowProcW(hwnd, msg, wparam, lparam) {
            hit if hit == HTCLIENT as LRESULT => HTCAPTION as LRESULT,
            hit => hit,
        },
        WM_TIMER if wparam == TEND_TIMER => {
            tend(hwnd);
            0
        }
        WM_SIZING => {
            let r = &mut *(lparam as *mut RECT);
            let mut t = (r.left, r.top, r.right, r.bottom);
            keep_shape(wparam as u32, &mut t);
            (r.left, r.top, r.right, r.bottom) = t;
            1
        }
        WM_GETMINMAXINFO => {
            let m = &mut *(lparam as *mut MINMAXINFO);
            m.ptMinTrackSize.x = scaled(hwnd, MIN.0);
            m.ptMinTrackSize.y = scaled(hwnd, MIN.1);
            0
        }
        WM_WINDOWPOSCHANGED => {
            follow(hwnd);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Puts the video and the controls over the window's whole area.
unsafe fn follow(hwnd: HWND) {
    let surface = SURFACE.load(Ordering::SeqCst);
    if surface == 0 {
        return;
    }
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut at = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if GetClientRect(hwnd, &mut rc) == 0 || GetWindowRect(hwnd, &mut at) == 0 || rc.right <= 0 || rc.bottom <= 0 {
        return;
    }
    SetWindowPos(surface as HWND, HWND_TOP, 0, 0, rc.right, rc.bottom, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    let overlay = OVERLAY.load(Ordering::SeqCst);
    if overlay != 0 {
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS;
        SetWindowPos(overlay as HWND, std::ptr::null_mut(), at.left, at.top, rc.right, rc.bottom, flags);
    }
}

/// Puts the controls back if something hid, moved or let go of them.
unsafe fn tend(hwnd: HWND) {
    let overlay = OVERLAY.load(Ordering::SeqCst) as HWND;
    if SURFACE.load(Ordering::SeqCst) == 0 || overlay.is_null() || IsWindow(overlay) == 0 {
        return;
    }
    let (mut here, mut there): (RECT, RECT) = (std::mem::zeroed(), std::mem::zeroed());
    GetWindowRect(hwnd, &mut here);
    GetWindowRect(overlay, &mut there);
    let same = (here.left, here.top, here.right, here.bottom) == (there.left, there.top, there.right, there.bottom);
    if same && IsWindowVisible(overlay) != 0 {
        return;
    }
    SetWindowLongPtrW(overlay, GWLP_HWNDPARENT, hwnd as isize);
    SetWindowPos(overlay, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
    follow(hwnd);
}

fn class_name() -> &'static [u16] {
    static CLASS: OnceLock<Vec<u16>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let name = wide("TunrPictureInPicture");
        // SAFETY: all pointers are valid for the call; registering twice just fails harmlessly.
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: GetModuleHandleW(std::ptr::null()),
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH,
                lpszMenuName: std::ptr::null(),
                lpszClassName: name.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            RegisterClassExW(&wc);
        }
        name
    })
}

/// The bottom-right corner of the screen `main` is on, or where it was last
/// time if that is still on a screen.
unsafe fn start_at(main: HWND) -> (i32, i32, i32, i32) {
    if let Some((x, y, w, h)) = *LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner) {
        let r = RECT { left: x, top: y, right: x + w, bottom: y + h };
        if !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_null() {
            return (x, y, w, h);
        }
    }
    let (w, h, m) = (scaled(main, START.0), scaled(main, START.1), scaled(main, MARGIN));
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 {
        return (m, m, w, h);
    }
    (mi.rcWork.right - w - m, mi.rcWork.bottom - h - m, w, h)
}

/// Moves the video `surface` (and the controls in `overlay`) out of `main`.
pub fn pip_enter(surface: isize, overlay: Option<isize>, main: isize) -> AppResult<()> {
    // SAFETY: live windows of this process, on the thread that owns them.
    unsafe {
        let mut hwnd = PIP.load(Ordering::SeqCst) as HWND;
        if hwnd.is_null() {
            let title = wide("TUNR picture-in-picture");
            hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name().as_ptr(),
                title.as_ptr(),
                // The (invisible) sizing frame lets it be resized.
                WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN,
                0,
                0,
                1,
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return Err(AppError::Playback(format!("picture-in-picture window: {}", std::io::Error::last_os_error())));
            }
            let round = DWMWCP_ROUND;
            let no_border: u32 = 0xFFFF_FFFE;
            DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, (&round as *const i32).cast(), 4);
            DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR as u32, (&no_border as *const u32).cast(), 4);
            PIP.store(hwnd as isize, Ordering::SeqCst);
        }
        super::surface::cancel_ease(surface);
        let (x, y, w, h) = start_at(main as HWND);
        if SetParent(surface as HWND, hwnd).is_null() {
            return Err(AppError::Playback(format!("picture-in-picture: {}", std::io::Error::last_os_error())));
        }
        // The mouse goes to the window under the picture, if it ever gets past the controls.
        EnableWindow(surface as HWND, 0);
        SURFACE.store(surface, Ordering::SeqCst);
        OVERLAY.store(overlay.unwrap_or(0), Ordering::SeqCst);
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        if let Some(o) = overlay {
            // Owned by this window instead of the main one: above it, and
            // still there when the main window is minimized.
            SetWindowLongPtrW(o as HWND, GWLP_HWNDPARENT, hwnd as isize);
            SetWindowPos(o as HWND, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
        }
        follow(hwnd);
        SetTimer(hwnd, TEND_TIMER, TEND_MS, None);
    }
    Ok(())
}

/// Puts the video and the controls back in `main` (hidden, until the page
/// says where they go).
pub fn pip_exit(surface: isize, overlay: Option<isize>, main: isize) {
    let hwnd = PIP.load(Ordering::SeqCst) as HWND;
    SURFACE.store(0, Ordering::SeqCst);
    OVERLAY.store(0, Ordering::SeqCst);
    // SAFETY: live windows of this process, on the thread that owns them.
    unsafe {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if !hwnd.is_null() && GetWindowRect(hwnd, &mut r) != 0 && r.right - r.left > 1 {
            *LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((r.left, r.top, r.right - r.left, r.bottom - r.top));
        }
        if !hwnd.is_null() {
            KillTimer(hwnd, TEND_TIMER);
        }
        EnableWindow(surface as HWND, 1);
        ShowWindow(surface as HWND, SW_HIDE);
        SetParent(surface as HWND, main as HWND);
        if let Some(o) = overlay {
            SetWindowLongPtrW(o as HWND, GWLP_HWNDPARENT, main);
            SetWindowPos(o as HWND, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_HIDEWINDOW);
        }
        if !hwnd.is_null() {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Where the window goes when the mouse has moved by `(dx, dy)` since it was
/// at `r`, held by an edge or corner (`None`: anywhere else, which moves it).
fn dragged(r: (i32, i32, i32, i32), edge: Option<u32>, (dx, dy): (i32, i32), min: (i32, i32)) -> (i32, i32, i32, i32) {
    let mut t = r;
    let Some(edge) = edge else { return (t.0 + dx, t.1 + dy, t.2 + dx, t.3 + dy) };
    match edge {
        WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT => t.0 = (t.0 + dx).min(t.2 - min.0),
        WMSZ_RIGHT | WMSZ_TOPRIGHT | WMSZ_BOTTOMRIGHT => t.2 = (t.2 + dx).max(t.0 + min.0),
        WMSZ_TOP => t.1 = (t.1 + dy).min(t.3 - min.1),
        _ => t.3 = (t.3 + dy).max(t.1 + min.1),
    }
    keep_shape(edge, &mut t);
    t
}

/// Moves the window with the mouse (or resizes it, by an edge such as "se"),
/// until the button is released.
///
/// The system's own move loop is not used: started from another process's
/// click (the controls are a web page), it can miss the release, and the
/// window then stays stuck to the pointer.
pub fn pip_drag(edge: Option<&str>) {
    static DRAGGING: AtomicBool = AtomicBool::new(false);
    let edge = match edge {
        Some("n") => Some(WMSZ_TOP),
        Some("s") => Some(WMSZ_BOTTOM),
        Some("w") => Some(WMSZ_LEFT),
        Some("e") => Some(WMSZ_RIGHT),
        Some("nw") => Some(WMSZ_TOPLEFT),
        Some("ne") => Some(WMSZ_TOPRIGHT),
        Some("sw") => Some(WMSZ_BOTTOMLEFT),
        Some("se") => Some(WMSZ_BOTTOMRIGHT),
        _ => None,
    };
    let id = PIP.load(Ordering::SeqCst);
    if id == 0 || SURFACE.load(Ordering::SeqCst) == 0 || DRAGGING.swap(true, Ordering::SeqCst) {
        return;
    }
    let started = std::thread::Builder::new().name("player-pip-drag".into()).spawn(move || {
        // SAFETY: reads the mouse; moves our window with async calls (which fail harmlessly once it is gone).
        unsafe {
            let hwnd = id as HWND;
            let held = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
            let (mut r, mut from): (RECT, POINT) = (std::mem::zeroed(), std::mem::zeroed());
            let min = (scaled(hwnd, MIN.0), scaled(hwnd, MIN.1));
            if GetWindowRect(hwnd, &mut r) != 0 && GetCursorPos(&mut from) != 0 {
                let mut last = (0, 0);
                while GetAsyncKeyState(i32::from(held)) < 0 && PIP.load(Ordering::SeqCst) == id && SURFACE.load(Ordering::SeqCst) != 0 {
                    let mut p: POINT = std::mem::zeroed();
                    if GetCursorPos(&mut p) != 0 && (p.x - from.x, p.y - from.y) != last {
                        last = (p.x - from.x, p.y - from.y);
                        let t = dragged((r.left, r.top, r.right, r.bottom), edge, last, min);
                        let size = if edge.is_none() { SWP_NOSIZE } else { 0 };
                        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS | size;
                        SetWindowPos(hwnd, std::ptr::null_mut(), t.0, t.1, t.2 - t.0, t.3 - t.1, flags);
                    }
                    // Once per screen refresh.
                    if DwmFlush() != 0 {
                        std::thread::sleep(std::time::Duration::from_millis(8));
                    }
                }
            }
        }
        DRAGGING.store(false, Ordering::SeqCst);
    });
    if started.is_err() {
        DRAGGING.store(false, Ordering::SeqCst);
    }
}

/// Closes the window (the video must have left it, or be gone).
pub fn pip_destroy() {
    SURFACE.store(0, Ordering::SeqCst);
    OVERLAY.store(0, Ordering::SeqCst);
    let hwnd = PIP.swap(0, Ordering::SeqCst) as HWND;
    if !hwnd.is_null() {
        // SAFETY: our window, on its own thread.
        unsafe { DestroyWindow(hwnd) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizing_keeps_the_picture_shape() {
        let mut r = (0, 0, 640, 100);
        keep_shape(WMSZ_RIGHT, &mut r);
        assert_eq!(r, (0, 0, 640, 360));
        let mut r = (0, 0, 10, 360);
        keep_shape(WMSZ_BOTTOM, &mut r);
        assert_eq!(r, (0, 0, 640, 360));
        // From the top left, the bottom right corner stays put.
        let mut r = (0, 0, 640, 500);
        keep_shape(WMSZ_TOPLEFT, &mut r);
        assert_eq!(r, (0, 140, 640, 500));
    }

    #[test]
    fn dragging_moves_or_resizes_and_never_below_the_smallest_size() {
        let at = (100, 100, 740, 460);
        assert_eq!(dragged(at, None, (10, -5), (320, 180)), (110, 95, 750, 455));
        assert_eq!(dragged(at, Some(WMSZ_BOTTOMRIGHT), (160, 0), (320, 180)), (100, 100, 900, 550));
        // The far corner stays put, however far the mouse goes.
        assert_eq!(dragged(at, Some(WMSZ_TOPLEFT), (5000, 5000), (320, 180)), (420, 280, 740, 460));
        assert_eq!(dragged(at, Some(WMSZ_LEFT), (5000, 0), (320, 180)), (420, 100, 740, 280));
    }
}
