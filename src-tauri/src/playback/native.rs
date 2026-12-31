//! The native window pieces playback draws into, behind one API for every
//! platform: the video surface (a child window the engine renders into), the
//! blurred backdrops under the controls, and a few window-handle helpers.
//!
//! Windows has the real implementation ([`super::surface`], [`super::backdrop`]).
//! iOS has its own surface (`super::ios`). Every other platform gets [`fallback`], which reports that native playback
//! is unavailable, so the manager and multi-view carry no `cfg` of their own.
//! A port implements the same items for its platform (the test below keeps
//! both sets of signatures identical) and selects them here.
//!
//! Handles are opaque `isize` values: a window handle on Windows, whatever
//! the platform's equivalent is elsewhere.

use tauri::{Runtime, WebviewWindow, Window};

#[cfg(target_os = "ios")]
pub use super::ios::*;
#[cfg(not(any(windows, target_os = "ios")))]
pub use fallback::*;
#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use super::*;
    use crate::error::{AppError, AppResult};

    pub use crate::playback::backdrop::{window_rect, Backdrop, Placement};
    /// Opens Windows' own panel of wireless displays.
    pub fn open_wireless_display() -> AppResult<()> {
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (verb, what) = (wide("open"), wide("ms-settings-connectabledevices:devicediscovery"));
        // SAFETY: both strings are NUL-terminated and outlive the call.
        let r = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), what.as_ptr(), std::ptr::null(), std::ptr::null(), 1)
        };
        if r as isize > 32 {
            Ok(())
        } else {
            Err(crate::error::AppError::Internal("Windows could not open its wireless display panel".into()))
        }
    }

    pub use crate::playback::pip::{pip_destroy, pip_drag, pip_enter, pip_exit, pip_on_leave};
    pub use crate::playback::surface::{clear_corner, ease, easing_now, fill_parent, held_in_corner, parent_client, set_round, VideoSurface};

    /// The window to create surfaces in.
    pub fn parent_handle<R: Runtime>(window: &Window<R>) -> AppResult<isize> {
        Ok(window.hwnd().map_err(|e| AppError::Internal(format!("window handle: {e}")))?.0 as isize)
    }

    /// A webview window's handle, when it has one.
    pub fn webview_handle<R: Runtime>(window: &WebviewWindow<R>) -> Option<isize> {
        window.hwnd().ok().map(|h| h.0 as isize)
    }

    /// Moves and shows (or hides) a window without activating it or waiting
    /// for its thread. False when the platform call failed; the caller then
    /// uses the toolkit's own (slower) calls.
    pub fn place_window(handle: isize, at: Option<(i32, i32, i32, i32)>) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
            SWP_SHOWWINDOW,
        };
        let hwnd = handle as windows_sys::Win32::Foundation::HWND;
        let common = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
        // SAFETY: a live window handle from the caller; the async flag makes this safe from any thread.
        let ok = unsafe {
            match at {
                Some((x, y, w, h)) => SetWindowPos(hwnd, std::ptr::null_mut(), x, y, w.max(1), h.max(1), common | SWP_SHOWWINDOW),
                None => SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, common | SWP_NOMOVE | SWP_NOSIZE | SWP_HIDEWINDOW),
            }
        };
        ok != 0
    }
}

/// Stand-ins for platforms without a native surface yet. Compiled everywhere
/// (and checked against the Windows signatures in the tests) so it can't rot.
#[cfg_attr(any(windows, target_os = "ios"), allow(dead_code))]
pub mod fallback {
    use super::*;
    use crate::error::{AppError, AppResult};
    use crate::playback::SurfaceRect;

    fn unavailable() -> AppError {
        AppError::PlayerUnavailable("native playback is only implemented on Windows".into())
    }

    pub struct VideoSurface(());

    impl VideoSurface {
        pub fn create_child(_parent: isize) -> AppResult<Self> {
            Err(unavailable())
        }
        pub fn create_toplevel(_title: &str, _width: i32, _height: i32) -> AppResult<Self> {
            Err(unavailable())
        }
        pub fn hwnd(&self) -> isize {
            0
        }
        pub fn set_bounds(&self, _rect: Option<SurfaceRect>) {}
        pub fn set_corner(&self, _right: i32, _bottom: i32, _width: i32, _height: i32, _overlay: Option<isize>) {}
        pub fn destroy(self) {}
    }

    pub fn open_wireless_display() -> AppResult<()> {
        Err(unavailable())
    }

    pub fn ease(_surface: isize) {}

    pub fn set_round(_surface: isize, _radius: i32) {}

    pub fn pip_enter(_surface: isize, _overlay: Option<isize>, _main: isize) -> AppResult<()> {
        Err(unavailable())
    }

    pub fn pip_exit(_surface: isize, _overlay: Option<isize>, _main: isize) {}

    pub fn pip_on_leave(_leave: Box<dyn Fn() + Send + Sync>) {}

    pub fn pip_drag(_edge: Option<&str>) {}

    pub fn pip_destroy() {}

    pub fn fill_parent(_surface: Option<isize>, _overlay: Option<isize>, _backdrops: [Option<isize>; 4]) {}

    pub fn parent_client(_surface: isize) -> Option<(i32, i32)> {
        None
    }

    pub fn clear_corner() {}

    pub fn held_in_corner(_surface: isize) -> bool {
        false
    }

    pub fn easing_now(_surface: isize) -> bool {
        false
    }

    pub struct Placement {
        pub x: i32,
        pub y: i32,
        pub width: i32,
        pub height: i32,
    }

    pub fn window_rect(_handle: isize) -> Option<(i32, i32, i32, i32)> {
        None
    }

    pub struct Backdrop(());

    impl Backdrop {
        pub fn create(_owner: isize) -> AppResult<Self> {
            Err(unavailable())
        }
        pub fn hwnd(&self) -> isize {
            0
        }
        pub fn place(&mut self, _at: Option<Placement>, _above: isize) {}
        pub fn hide_now(&self) {}
        pub fn blurs(&self) -> bool {
            false
        }
        pub fn destroy(self) {}
    }

    pub fn parent_handle<R: Runtime>(_window: &Window<R>) -> AppResult<isize> {
        Err(unavailable())
    }

    pub fn webview_handle<R: Runtime>(_window: &WebviewWindow<R>) -> Option<isize> {
        None
    }

    pub fn place_window(_handle: isize, _at: Option<(i32, i32, i32, i32)>) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AppResult;
    use crate::playback::SurfaceRect;

    /// Fails to compile when an implementation drifts from the shared API.
    macro_rules! api {
        ($m:path) => {{
            use $m as m;
            let _: fn(isize) -> AppResult<m::VideoSurface> = m::VideoSurface::create_child;
            let _: fn(&str, i32, i32) -> AppResult<m::VideoSurface> = m::VideoSurface::create_toplevel;
            let _: fn(&m::VideoSurface) -> isize = m::VideoSurface::hwnd;
            let _: fn(&m::VideoSurface, Option<SurfaceRect>) = m::VideoSurface::set_bounds;
            let _: fn(m::VideoSurface) = m::VideoSurface::destroy;
            let _: fn(Option<isize>, Option<isize>, [Option<isize>; 4]) = m::fill_parent;
            let _: fn(isize) = m::ease;
            let _: fn() -> AppResult<()> = m::open_wireless_display;
            let _: fn(isize, i32) = m::set_round;
            let _: fn(isize, Option<isize>, isize) -> AppResult<()> = m::pip_enter;
            let _: fn(isize, Option<isize>, isize) = m::pip_exit;
            let _: fn(Option<&str>) = m::pip_drag;
            let _: fn() = m::pip_destroy;
            let _: fn(Box<dyn Fn() + Send + Sync>) = m::pip_on_leave;
            let _: fn(isize) -> Option<(i32, i32, i32, i32)> = m::window_rect;
            let _ = m::Placement { x: 0, y: 0, width: 1, height: 1 };
            let _: fn(isize) -> AppResult<m::Backdrop> = m::Backdrop::create;
            let _: fn(&m::Backdrop) -> isize = m::Backdrop::hwnd;
            let _: fn(&mut m::Backdrop, Option<m::Placement>, isize) = m::Backdrop::place;
            let _: fn(&m::Backdrop) = m::Backdrop::hide_now;
            let _: fn(&m::Backdrop) -> bool = m::Backdrop::blurs;
            let _: fn(m::Backdrop) = m::Backdrop::destroy;
            let _: fn(&Window<tauri::Wry>) -> AppResult<isize> = m::parent_handle::<tauri::Wry>;
            let _: fn(&WebviewWindow<tauri::Wry>) -> Option<isize> = m::webview_handle::<tauri::Wry>;
            let _: fn(isize, Option<(i32, i32, i32, i32)>) -> bool = m::place_window;
        }};
    }

    #[test]
    fn every_implementation_has_the_same_api() {
        api!(super::fallback);
        #[cfg(windows)]
        api!(super::win);
    }

    #[test]
    fn the_fallback_says_playback_is_unavailable() {
        let e = fallback::VideoSurface::create_child(0).err().expect("no surface");
        assert!(matches!(e, crate::error::AppError::PlayerUnavailable(_)), "{e:?}");
        assert!(fallback::Backdrop::create(0).is_err());
        assert!(!fallback::place_window(0, None));
        assert_eq!(fallback::window_rect(0), None);
    }
}
