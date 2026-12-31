//! The iPhone and iPad video surface: a view over the page, holding the Metal
//! layer libmpv draws into (through MoltenVK).
//!
//! The view sits inside the web view's scroll view, so a place measured by the
//! page needs no correction for the notch. Touches pass through it to the page.

use std::ffi::c_void;
use std::sync::mpsc;
use std::time::Duration;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use tauri::{Manager, Runtime, WebviewWindow, Window};

use super::native::fallback;
use super::SurfaceRect;
use crate::error::{AppError, AppResult};

pub use fallback::{
    clear_corner, ease, easing_now, fill_parent, held_in_corner, open_wireless_display, parent_client, pip_destroy, pip_drag, pip_enter,
    pip_exit, pip_on_leave, place_window, webview_handle, window_rect, Backdrop, Placement,
};

/// Our Metal layer class. MoltenVK briefly sets a drawable of 1x1 while it
/// rebuilds its images, which would stay on screen as one stretched pixel.
fn layer_class() -> &'static AnyClass {
    static CLASS: std::sync::OnceLock<&'static AnyClass> = std::sync::OnceLock::new();
    CLASS.get_or_init(|| {
        extern "C-unwind" fn set_drawable_size(this: &AnyObject, _: Sel, size: CGSize) {
            if size.width > 1.0 && size.height > 1.0 {
                // SAFETY: the superclass is CAMetalLayer, which has this method.
                unsafe { msg_send![super(this, class!(CAMetalLayer)), setDrawableSize: size] }
            }
        }
        let mut b = ClassBuilder::new(c"TunrMetalLayer", class!(CAMetalLayer)).expect("the class is registered once");
        // SAFETY: the signature is that of CAMetalLayer's own setter.
        unsafe { b.add_method(sel!(setDrawableSize:), set_drawable_size as extern "C-unwind" fn(_, _, _)) };
        b.register()
    })
}

/// Runs `f` on the main thread, in the order asked.
fn on_main(f: impl FnOnce() + Send + 'static) {
    dispatch2::DispatchQueue::main().exec_async(f);
}

/// The view and its layer, each kept alive by one reference of ours.
pub struct VideoSurface {
    view: isize,
    layer: isize,
}

impl VideoSurface {
    /// Main thread only. `parent` is the web view.
    pub fn create_child(parent: isize) -> AppResult<Self> {
        if parent == 0 {
            return Err(AppError::Internal("the page has no view".into()));
        }
        let frame = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 320.0, height: 180.0 } };
        // SAFETY: on the main thread; `parent` is the live web view, and every
        // message is one its class has.
        unsafe {
            let web = &*(parent as *const AnyObject);
            let host: Option<Retained<AnyObject>> = msg_send![web, scrollView];
            let host = host.ok_or_else(|| AppError::Internal("the page has no scroll view".into()))?;
            let alloc: Allocated<AnyObject> = msg_send![class!(UIView), alloc];
            let view: Retained<AnyObject> = msg_send![alloc, initWithFrame: frame];
            let black: Retained<AnyObject> = msg_send![class!(UIColor), blackColor];
            let _: () = msg_send![&*view, setBackgroundColor: &*black];
            let _: () = msg_send![&*view, setUserInteractionEnabled: Bool::NO];
            let _: () = msg_send![&*view, setClipsToBounds: Bool::YES];
            let _: () = msg_send![&*view, setHidden: Bool::YES];

            let layer: Retained<AnyObject> = msg_send![layer_class(), new];
            let scale = screen_scale();
            let _: () = msg_send![&*layer, setContentsScale: scale];
            let _: () = msg_send![&*layer, setFramebufferOnly: Bool::YES];
            let _: () = msg_send![&*layer, setOpaque: Bool::YES];
            let _: () = msg_send![&*layer, setFrame: frame];
            let _: () = msg_send![&*layer, setDrawableSize: CGSize { width: 320.0 * scale, height: 180.0 * scale }];
            let root: Retained<AnyObject> = msg_send![&*view, layer];
            let _: () = msg_send![&*root, addSublayer: &*layer];
            let _: () = msg_send![&*host, addSubview: &*view];
            Ok(Self { view: Retained::into_raw(view) as isize, layer: Retained::into_raw(layer) as isize })
        }
    }

    pub fn create_toplevel(title: &str, width: i32, height: i32) -> AppResult<Self> {
        fallback::VideoSurface::create_toplevel(title, width, height).map(|_| Self { view: 0, layer: 0 })
    }

    /// What libmpv draws into: the Metal layer.
    pub fn hwnd(&self) -> isize {
        self.layer
    }

    /// Moves the picture to `rect` (physical pixels in the page), or hides it.
    pub fn set_bounds(&self, rect: Option<SurfaceRect>) {
        let (view, layer) = (self.view, self.layer);
        on_main(move || {
            // SAFETY: on the main thread. `destroy` gives its references back
            // from the same queue, after every move sent before it.
            unsafe {
                let (view, layer) = (&*(view as *const AnyObject), &*(layer as *const AnyObject));
                let _: () = msg_send![view, setHidden: Bool::new(rect.is_none())];
                keep_screen_on(rect.is_some());
                let Some(r) = rect else { return };
                let scale = screen_scale();
                let size = CGSize { width: (r.width / scale).max(2.0), height: (r.height / scale).max(2.0) };
                let frame = CGRect { origin: CGPoint { x: r.x / scale, y: r.y / scale }, size };
                // Moved at once: a layer's changes are animated otherwise.
                let _: () = msg_send![class!(CATransaction), begin];
                let _: () = msg_send![class!(CATransaction), setDisableActions: Bool::YES];
                let _: () = msg_send![view, setFrame: frame];
                let _: () = msg_send![layer, setFrame: CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size }];
                let drawable = CGSize { width: (size.width * scale).round(), height: (size.height * scale).round() };
                let _: () = msg_send![layer, setDrawableSize: drawable];
                let _: () = msg_send![class!(CATransaction), commit];
            }
        });
    }

    pub fn set_corner(&self, _right: i32, _bottom: i32, _width: i32, _height: i32, _overlay: Option<isize>) {}

    /// Only once libmpv has let go of the layer.
    pub fn destroy(self) {
        on_main(move || {
            // SAFETY: on the main thread; takes back the two references made in
            // `create_child`, once (`self` is gone).
            unsafe {
                let view = Retained::from_raw(self.view as *mut AnyObject);
                let layer = Retained::from_raw(self.layer as *mut AnyObject);
                if let Some(view) = &view {
                    let _: () = msg_send![&**view, removeFromSuperview];
                }
                keep_screen_on(false);
                drop((view, layer));
            }
        });
    }
}

/// Physical pixels per point.
///
/// # Safety
/// Main thread only.
unsafe fn screen_scale() -> f64 {
    let screen: Retained<AnyObject> = msg_send![class!(UIScreen), mainScreen];
    let scale: f64 = msg_send![&*screen, scale];
    scale.max(1.0)
}

/// The phone does not lock itself while a picture shows.
///
/// # Safety
/// Main thread only.
unsafe fn keep_screen_on(on: bool) {
    let app: Retained<AnyObject> = msg_send![class!(UIApplication), sharedApplication];
    let _: () = msg_send![&*app, setIdleTimerDisabled: Bool::new(on)];
}

/// Rounds the picture's corners; 0 for square.
pub fn set_round(_surface: isize, _radius: i32) {}

/// The web view of `window`. Not for the main thread: it waits for it.
pub fn parent_handle<R: Runtime>(window: &Window<R>) -> AppResult<isize> {
    let page: WebviewWindow<R> =
        window.app_handle().get_webview_window(window.label()).ok_or_else(|| AppError::Internal("main window missing".into()))?;
    let (tx, rx) = mpsc::channel();
    page.with_webview(move |w| {
        let _ = tx.send(w.inner() as *mut c_void as isize);
    })
    .map_err(|e| AppError::Internal(format!("web view: {e}")))?;
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| AppError::Internal("the web view did not answer".into()))
}
