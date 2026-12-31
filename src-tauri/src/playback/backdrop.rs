//! Blurred glass under the player's controls: the title bar and the tools at
//! the top, the dock at the bottom and the menu they open, one window each.
//!
//! The controls are drawn by a transparent overlay window, a separate OS
//! window from the native video, so CSS `backdrop-filter` has nothing to
//! blur. This is a small owned popup placed just below the overlay, exactly
//! under the dock, that asks DWM to blur what is behind it (the video). It
//! never takes focus or clicks, and draws nothing itself: the overlay paints
//! the dock's tint and rim on top.
//!
//! Measured on Windows 11 (examples/backdrop_probe.rs, screenshots of each
//! method over a striped window): for a window that is never active, the
//! plain accent blur (state 3) and the Windows 11 system backdrops draw black
//! or a flat grey; the acrylic accent (state 4) blurs. Custom window regions
//! are ignored by it, but DWM's own rounded corners clip it cleanly, so the
//! dock uses DWM's corner radius (8 px, scaled). If the call is unavailable
//! the window stays hidden and the dock keeps its tinted glass.
//!
//! Create, place and destroy on the thread that owns the main window.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows_sys::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, PostMessageW, SetWindowPos, ShowWindow, MA_NOACTIVATE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, WM_APP, WM_MOUSEACTIVATE, WM_NCHITTEST, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    WS_POPUP,
};

use crate::error::{AppError, AppResult};

const HTTRANSPARENT: LRESULT = -1;
/// Hide, unless the blur was placed after this was asked (`wparam`: `PLACED` then).
const WM_HIDE_NOW: u32 = WM_APP + 1;
/// Counts the placements. A hide asked from another thread can arrive after
/// the placement that followed it, and took away the blur just shown: the
/// controls had none until they moved again (3 of 24 times the window was
/// maximized or restored).
static PLACED: AtomicUsize = AtomicUsize::new(0);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // Clicks pass through to the overlay above or the window below.
        WM_NCHITTEST => HTTRANSPARENT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_HIDE_NOW => {
            if wparam == PLACED.load(Ordering::SeqCst) {
                ShowWindow(hwnd, SW_HIDE);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

static CLASS: OnceLock<Vec<u16>> = OnceLock::new();

fn class_name() -> &'static [u16] {
    CLASS.get_or_init(|| {
        let name = wide("TunrPlayerBackdrop");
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
                // Black is fully transparent under the accent blur: only the blur shows.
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

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    gradient: u32,
    animation: u32,
}

#[repr(C)]
struct CompositionData {
    attribute: u32,
    data: *mut std::ffi::c_void,
    size: usize,
}

type SetWindowCompositionAttribute = unsafe extern "system" fn(HWND, *mut CompositionData) -> i32;

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;
/// Tint mixed into the blur, ABGR: near-black at 12 %, so the picture shows through.
const ACRYLIC_TINT: u32 = 0x1e_10_0d_0c;
/// DWMWA_COLOR_NONE: no system border line.
const NO_BORDER: u32 = 0xFFFF_FFFE;

/// Turns on DWM acrylic blur behind `hwnd`, with rounded corners. False when
/// the system does not offer it.
unsafe fn enable_blur(hwnd: HWND) -> bool {
    let round = DWMWCP_ROUND;
    DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, (&round as *const i32).cast(), 4);
    DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR as u32, (&NO_BORDER as *const u32).cast(), 4);
    let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
    if user32.is_null() {
        return false;
    }
    let Some(proc) = GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr().cast()) else { return false };
    // SAFETY: the export has this signature on every Windows version that has it.
    let set: SetWindowCompositionAttribute = std::mem::transmute(proc);
    let mut policy = AccentPolicy { state: ACCENT_ENABLE_ACRYLICBLURBEHIND, flags: 0, gradient: ACRYLIC_TINT, animation: 0 };
    let mut data = CompositionData {
        attribute: WCA_ACCENT_POLICY,
        data: (&mut policy as *mut AccentPolicy).cast(),
        size: std::mem::size_of::<AccentPolicy>(),
    };
    set(hwnd, &mut data) != 0
}

/// Where the blur goes, in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// A window's screen rectangle: x, y, width, height.
pub fn window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: reads into a local; an invalid handle just fails.
    (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd as HWND, &mut r) } != 0)
        .then_some((r.left, r.top, r.right - r.left, r.bottom - r.top))
}

pub struct Backdrop {
    hwnd: isize,
    blur: bool,
}

impl Backdrop {
    /// A hidden backdrop owned by `owner` (the main window).
    pub fn create(owner: isize) -> AppResult<Self> {
        let class = class_name();
        // SAFETY: class is registered; all pointers valid for the call.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                owner as HWND,
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(AppError::Playback(format!("backdrop window: {}", std::io::Error::last_os_error())));
        }
        // SAFETY: hwnd is the window just created.
        let blur = unsafe { enable_blur(hwnd) };
        if !blur {
            tracing::info!("player backdrop blur unavailable; using tinted glass only");
        }
        Ok(Self { hwnd: hwnd as isize, blur })
    }

    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    pub fn blurs(&self) -> bool {
        self.blur
    }

    /// Shows the blur at `at`, just below `above` (the overlay), or hides it.
    pub fn place(&mut self, at: Option<Placement>, above: isize) {
        let hwnd = self.hwnd as HWND;
        PLACED.fetch_add(1, Ordering::SeqCst);
        // SAFETY: hwnd is our window; called on its owning thread.
        unsafe {
            match at {
                Some(p) if self.blur && p.width > 0 && p.height > 0 => {
                    SetWindowPos(hwnd, above as HWND, p.x, p.y, p.width, p.height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
                _ => {
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
        }
    }

    /// Hides the blur now, from any thread (`place` needs the window's own
    /// thread, which is busiest exactly when the overlay is being resized).
    pub fn hide_now(&self) {
        // SAFETY: hwnd is our window; posting is safe from any thread.
        unsafe { PostMessageW(self.hwnd as HWND, WM_HIDE_NOW, PLACED.load(Ordering::SeqCst), 0) };
    }

    /// Must run on the thread that created the window.
    pub fn destroy(self) {
        // SAFETY: we own the window; caller guarantees the creating thread.
        unsafe { DestroyWindow(self.hwnd as HWND) };
    }
}
