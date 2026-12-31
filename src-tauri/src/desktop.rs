//! TUNR as a Windows program: one copy per library, keeping the computer
//! awake while something is being saved, and asking before a close that would
//! cost a recording.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use ts_rs::TS;

use crate::media::recordings::CloseWarning;
use crate::state::AppState;

#[cfg(windows)]
#[path = "desktop_windows.rs"]
mod system;
#[cfg(not(windows))]
#[path = "desktop_other.rs"]
mod system;

pub use system::*;

/// Brings the main window to the front.
pub fn show_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window("main") {
        #[cfg(desktop)]
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/* ---------------------------------------------------------------- close */

pub const CLOSE_ASK_EVENT: &str = "app://confirm-close";
/// Recordings starting within this long are lost if TUNR closes now.
const SOON_MS: i64 = 12 * 3_600_000;

/// The close going on was checked, or confirmed.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// The interface is showing the question.
static ASKED: AtomicBool = AtomicBool::new(false);

pub fn closing() -> bool {
    CLOSING.load(Ordering::SeqCst)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum CloseAnswer {
    /// The question is on screen.
    Shown,
    Close,
    Keep,
}

/// What closing TUNR now would cost: recordings running or due soon.
pub async fn close_cost<R: Runtime>(app: &AppHandle<R>) -> Option<CloseWarning> {
    let s = app.try_state::<AppState>()?;
    let now = crate::media::now_ms();
    let read = s.db.read(move |c| crate::media::recordings::close_warning(c, now, now + SOON_MS));
    // A database that cannot answer never keeps the window open.
    tokio::time::timeout(std::time::Duration::from_secs(2), read).await.ok().and_then(Result::ok).flatten()
}

/// The main window was asked to close: closes it unless that would cost a
/// recording, in which case the interface asks first.
pub fn check_close<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(warning) = close_cost(&app).await else { return close(&app) };
        ASKED.store(false, Ordering::SeqCst);
        show_main(&app);
        let sent = app.emit_to("main", CLOSE_ASK_EVENT, warning).is_ok();
        // An interface that does not answer never keeps the window open either.
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        if !sent || !ASKED.load(Ordering::SeqCst) {
            close(&app);
        }
    });
}

/// Closes the main window without asking again.
fn close<R: Runtime>(app: &AppHandle<R>) {
    CLOSING.store(true, Ordering::SeqCst);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.close();
    }
}

#[tauri::command]
pub fn app_close_answer(app: AppHandle, answer: CloseAnswer) {
    match answer {
        CloseAnswer::Shown | CloseAnswer::Keep => ASKED.store(true, Ordering::SeqCst),
        CloseAnswer::Close => close(&app),
    }
}
