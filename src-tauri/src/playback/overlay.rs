//! The transparent overlay window that draws the player's controls over the
//! native video surface, and its placement.

use super::*;

/// Screen rectangle of the overlay window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ScreenRect {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: i32,
    pub(super) height: i32,
}

/// Moves and shows the overlay, or hides it for `None`, through Tauri: only
/// for when the native way (`native::place_window`) failed. That one does it in
/// one step (two show the controls at the old size for a frame), and in one
/// queue: mixed with this one, a late "show" landed after a "hide" and left
/// the controls on screen after leaving the player.
pub(super) fn move_overlay<R: Runtime>(overlay: &tauri::WebviewWindow<R>, at: Option<ScreenRect>) -> AppResult<()> {
    let werr = |e: tauri::Error| AppError::Internal(format!("overlay window: {e}"));
    match at {
        Some(at) => {
            overlay.set_position(PhysicalPosition::new(at.x, at.y)).map_err(werr)?;
            overlay.set_size(PhysicalSize::new(at.width.max(1) as u32, at.height.max(1) as u32)).map_err(werr)?;
            overlay.show().map_err(werr)
        }
        None => overlay.hide().map_err(werr),
    }
}

/// The main window's whole client area, in physical pixels.
pub(super) fn client_rect<R: Runtime>(app: &AppHandle<R>) -> Option<SurfaceRect> {
    let size = app.get_webview_window(MAIN_LABEL)?.inner_size().ok()?;
    (size.width > 0 && size.height > 0).then(|| SurfaceRect { x: 0.0, y: 0.0, width: f64::from(size.width), height: f64::from(size.height) })
}

/// A phone or a tablet has one window: the page draws the controls itself.
#[cfg(mobile)]
pub(super) fn ensure_overlay<R: Runtime>(_app: &AppHandle<R>) -> AppResult<()> {
    Ok(())
}

#[cfg(desktop)]
pub(super) fn ensure_overlay<R: Runtime>(app: &AppHandle<R>) -> AppResult<()> {
    if app.get_webview_window(OVERLAY_LABEL).is_some() {
        return Ok(());
    }
    let main = app
        .get_webview_window(MAIN_LABEL)
        .ok_or_else(|| AppError::Internal("main window missing".into()))?;
    let werr = |e: tauri::Error| AppError::Internal(format!("overlay window: {e}"));
    WebviewWindowBuilder::new(app, OVERLAY_LABEL, WebviewUrl::App("index.html?overlay=1".into()))
        .title("TUNR player overlay")
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        .focused(false)
        .visible(false)
        .parent(&main)
        .map_err(werr)?
        .build()
        .map_err(werr)?;
    Ok(())
}
